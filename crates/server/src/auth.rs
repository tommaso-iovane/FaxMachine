//! Sessioni del backend: il client prova la propria identità Matrix con un
//! OpenID token, il backend emette un JWT di breve durata.
use axum::{Json, extract::FromRequestParts, extract::State, http::request::Parts};
use jsonwebtoken::{DecodingKey, EncodingKey, Header, Validation, decode, encode};
use serde::{Deserialize, Serialize};
use shared::{SessionRequest, SessionResponse};

use crate::{
    SharedState,
    error::{ApiError, ApiResult},
};

const SESSION_TTL_SECS: u64 = 3600;

#[derive(Debug, Serialize, Deserialize)]
struct Claims {
    sub: String,
    admin: bool,
    exp: u64,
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
        Ok(AuthUser {
            user_id: data.claims.sub,
            is_admin: data.claims.admin,
        })
    }
}

impl AuthUser {
    /// Il JWT dice se l'utente era admin all'accesso; il ruolo può essere stato revocato
    /// nel frattempo, quindi si ricontrolla la admin room a ogni richiesta.
    pub async fn require_admin(&self, st: &SharedState) -> ApiResult<()> {
        if self.is_admin && st.hs.is_admin(&self.user_id).await? {
            Ok(())
        } else {
            Err(ApiError::Forbidden)
        }
    }

    /// Verifica (lato server, via Synapse) che l'utente sia membro della stanza.
    pub async fn require_member(&self, st: &SharedState, room_id: &str) -> ApiResult<()> {
        if st.hs.is_room_member(room_id, &self.user_id).await? {
            Ok(())
        } else {
            Err(ApiError::Forbidden)
        }
    }
}
