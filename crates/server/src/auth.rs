//! Sessioni del backend: il client prova la propria identità Matrix con un
//! OpenID token, il backend emette un JWT di breve durata.
use std::{collections::HashMap, sync::Mutex};

use axum::{
    Json,
    extract::{FromRequestParts, Path, State},
    http::request::Parts,
};
use jsonwebtoken::{DecodingKey, EncodingKey, Header, Validation, decode, encode};
use serde::{Deserialize, Serialize};
use shared::{SessionRequest, SessionResponse};

use crate::{
    SharedState,
    error::{ApiError, ApiResult},
    limits::Kind,
};

const SESSION_TTL_SECS: u64 = 3600;

#[derive(Debug, Serialize, Deserialize)]
struct Claims {
    sub: String,
    admin: bool,
    exp: u64,
    /// Emissione. I token di prima di questo campo valgono come vecchissimi.
    #[serde(default)]
    iat: u64,
}

/// Utenti a cui si sono revocate le sessioni (password reimpostata, account disattivato):
/// i token emessi fino a quel momento non valgono più. Sta in memoria: un riavvio lo perde,
/// ma i token durano al massimo [`SESSION_TTL_SECS`].
#[derive(Default)]
pub struct Revoked(Mutex<HashMap<String, u64>>);

impl Revoked {
    pub fn revoke(&self, user_id: &str) {
        let mut m = self.0.lock().unwrap();
        let now = now();
        m.retain(|_, at| *at + SESSION_TTL_SECS >= now);
        m.insert(user_id.to_string(), now);
    }

    fn contains(&self, user_id: &str, iat: u64) -> bool {
        self.0
            .lock()
            .unwrap()
            .get(user_id)
            .is_some_and(|at| iat <= *at)
    }
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

pub async fn create_session(
    State(st): State<SharedState>,
    Json(req): Json<SessionRequest>,
) -> ApiResult<Json<SessionResponse>> {
    let user_id = st.hs.openid_userinfo(&req.openid_token).await?;
    let is_admin = st.hs.is_admin(&user_id).await?;
    let claims = Claims {
        sub: user_id.clone(),
        admin: is_admin,
        exp: now() + SESSION_TTL_SECS,
        iat: now(),
    };
    let key = EncodingKey::from_secret(st.cfg.jwt_secret.as_bytes())
        .map_err(|e| ApiError::Internal(e.into()))?;
    let token =
        encode(&Header::default(), &claims, &key).map_err(|e| ApiError::Internal(e.into()))?;
    Ok(Json(SessionResponse {
        token,
        user_id,
        is_admin,
        expires_in: SESSION_TTL_SECS,
        service_user_id: st.hs.bot_user_id.clone(),
        gifs: st.cfg.klipy_api_key.is_some(),
        ai: st.cfg.puter_auth_token.is_some(),
    }))
}

/// Utente autenticato estratto dall'header `Authorization: Bearer <jwt>`.
pub struct AuthUser {
    pub user_id: String,
    pub is_admin: bool,
}

impl FromRequestParts<SharedState> for AuthUser {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, st: &SharedState) -> ApiResult<Self> {
        let header = parts
            .headers
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|h| h.to_str().ok())
            .and_then(|h| h.strip_prefix("Bearer "))
            .ok_or(ApiError::Unauthorized)?;
        let key = DecodingKey::from_secret(st.cfg.jwt_secret.as_bytes())
            .map_err(|e| ApiError::Internal(e.into()))?;
        let data = decode::<Claims>(header, &key, &Validation::default())
            .map_err(|_| ApiError::Unauthorized)?;
        if st.revoked.contains(&data.claims.sub, data.claims.iat) {
            return Err(ApiError::Unauthorized);
        }
        st.limits.hit(Kind::Any, &data.claims.sub)?;
        Ok(AuthUser {
            user_id: data.claims.sub,
            is_admin: data.claims.admin,
        })
    }
}

/// Utente autenticato e membro della stanza `{room_id}` del percorso. Va usato da ogni
/// endpoint che tocca una stanza: il controllo avviene prima di leggere il corpo.
pub struct RoomMember {
    pub user: AuthUser,
    pub room_id: String,
}

impl FromRequestParts<SharedState> for RoomMember {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, st: &SharedState) -> ApiResult<Self> {
        let user = AuthUser::from_request_parts(parts, st).await?;
        let Path(mut params) = Path::<HashMap<String, String>>::from_request_parts(parts, st)
            .await
            .map_err(|_| ApiError::BadRequest("percorso non valido".into()))?;
        let room_id = params
            .remove("room_id")
            .ok_or_else(|| ApiError::BadRequest("stanza mancante".into()))?;
        if !st.hs.is_room_member(&room_id, &user.user_id).await? {
            return Err(ApiError::Forbidden);
        }
        Ok(RoomMember { user, room_id })
    }
}

impl RoomMember {
    /// Livello di potere nella stanza: gli ospiti sono sotto 0, i moderatori da 50 in su.
    pub async fn power(&self, st: &SharedState) -> ApiResult<i64> {
        let power = st.hs.room_power(&self.room_id).await?;
        Ok(power.level(&self.user.user_id))
    }
}

/// Amministratore del server. Il JWT dice se lo era all'accesso; il ruolo può essere stato
/// revocato nel frattempo, quindi si ricontrolla la admin room a ogni richiesta.
pub struct Admin(pub AuthUser);

impl FromRequestParts<SharedState> for Admin {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, st: &SharedState) -> ApiResult<Self> {
        let user = AuthUser::from_request_parts(parts, st).await?;
        if user.is_admin && st.hs.is_admin(&user.user_id).await? {
            Ok(Admin(user))
        } else {
            Err(ApiError::Forbidden)
        }
    }
}
