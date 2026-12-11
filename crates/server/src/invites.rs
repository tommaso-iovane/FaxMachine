//! Link d'invito alle stanze. Il link porta un token firmato col segreto del backend
//! (stanza, chi l'ha creato, scadenza): niente stato sul server. Chi lo apre (un utente
//! già registrato: gli account li creano solo gli admin) viene invitato dal bot e il
//! client entra da solo.
//!
//! Il link vale finché non scade e finché chi l'ha creato resta nella stanza: uscendo, i
//! suoi link smettono di funzionare.
use axum::{
    Json,
    extract::{Path, State},
};
use jsonwebtoken::{DecodingKey, EncodingKey, Header, Validation, decode, encode};
use serde::{Deserialize, Serialize};
use shared::{CreateInviteRequest, INVITE_TTLS, InviteAccepted, InviteInfo, InviteLink};

use crate::{
    SharedState,
    auth::AuthUser,
    error::{ApiError, ApiResult},
};

/// Contenuto del token. Il campo `inv` lo distingue dai JWT di sessione (che hanno `sub` e
/// `admin`): un token non può essere scambiato per l'altro.
#[derive(Debug, Serialize, Deserialize)]
struct InviteClaims {
    /// Stanza.
    inv: String,
    /// Chi ha creato il link.
    by: String,
    exp: u64,
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn sign(secret: &str, claims: &InviteClaims) -> ApiResult<String> {
    let key =
        EncodingKey::from_secret(secret.as_bytes()).map_err(|e| ApiError::Internal(e.into()))?;
    encode(&Header::default(), claims, &key).map_err(|e| ApiError::Internal(e.into()))
}

fn verify(secret: &str, token: &str) -> ApiResult<InviteClaims> {
    let key =
        DecodingKey::from_secret(secret.as_bytes()).map_err(|e| ApiError::Internal(e.into()))?;
    let mut v = Validation {
        leeway: 0,
        ..Default::default()
    };
    v.set_required_spec_claims(&["exp"]);
    decode::<InviteClaims>(token.trim(), &key, &v)
        .map(|d| d.claims)
        .map_err(|e| match e.kind() {
            jsonwebtoken::errors::ErrorKind::ExpiredSignature => {
                ApiError::BadRequest("il link d'invito è scaduto".into())
            }
            _ => ApiError::BadRequest("link d'invito non valido".into()),
        })
}

/// Il link è valido solo se chi l'ha creato è ancora nella stanza.
async fn check_inviter(st: &SharedState, c: &InviteClaims) -> ApiResult<()> {
    if st.hs.is_room_member(&c.inv, &c.by).await? {
        Ok(())
    } else {
        Err(ApiError::BadRequest(
            "link d'invito non più valido: chi l'ha creato ha lasciato la stanza".into(),
        ))
    }
}

/// `POST /rooms/{room_id}/invites`: crea un link d'invito (solo i membri).
pub async fn create(
    State(st): State<SharedState>,
    user: AuthUser,
    Path(room_id): Path<String>,
    Json(req): Json<CreateInviteRequest>,
) -> ApiResult<Json<InviteLink>> {
    user.require_member(&st, &room_id).await?;
    if !INVITE_TTLS.contains(&req.ttl) {
        return Err(ApiError::BadRequest("durata del link non ammessa".into()));
    }
    let claims = InviteClaims {
        inv: room_id,
        by: user.user_id,
        exp: now() + req.ttl,
    };
    Ok(Json(InviteLink {
        token: sign(&st.cfg.jwt_secret, &claims)?,
        expires_at: claims.exp,
    }))
}

/// `GET /invites/{token}`: anteprima del link (stanza, chi invita, scadenza).
pub async fn info(
    State(st): State<SharedState>,
    user: AuthUser,
    Path(token): Path<String>,
) -> ApiResult<Json<InviteInfo>> {
    let c = verify(&st.cfg.jwt_secret, &token)?;
    check_inviter(&st, &c).await?;
    Ok(Json(InviteInfo {
        room_name: st.hs.room_name(&c.inv).await,
        already_member: st.hs.is_room_member(&c.inv, &user.user_id).await?,
        room_id: c.inv,
        inviter: c.by,
        expires_at: c.exp,
    }))
}

/// `POST /invites/{token}/accept`: il bot invita l'utente nella stanza; il client poi entra.
pub async fn accept(
    State(st): State<SharedState>,
    user: AuthUser,
    Path(token): Path<String>,
) -> ApiResult<Json<InviteAccepted>> {
    let c = verify(&st.cfg.jwt_secret, &token)?;
    check_inviter(&st, &c).await?;
    if !st.hs.is_room_member(&c.inv, &user.user_id).await? {
        tracing::info!(room = %c.inv, user = %user.user_id, by = %c.by, "invito da link");
        st.hs.invite(&c.inv, &user.user_id).await?;
    }
    Ok(Json(InviteAccepted { room_id: c.inv }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_firmato_e_scadenza() {
        let c = InviteClaims {
            inv: "!r:x".into(),
            by: "@a:x".into(),
            exp: now() + 60,
        };
        let t = sign("segreto", &c).unwrap();
        let back = verify("segreto", &t).unwrap();
        assert_eq!((back.inv.as_str(), back.by.as_str()), ("!r:x", "@a:x"));
        assert!(verify("altro", &t).is_err());

        let old = InviteClaims {
            exp: now() - 5,
            ..c
        };
        let t = sign("segreto", &old).unwrap();
        let err = verify("segreto", &t).err().unwrap().to_string();
        assert!(err.contains("scaduto"), "{err}");
    }

    #[test]
    fn un_jwt_di_sessione_non_e_un_invito() {
        #[derive(Serialize)]
        struct Session {
            sub: String,
            admin: bool,
            exp: u64,
        }
        let key = EncodingKey::from_secret(b"segreto").unwrap();
        let t = encode(
            &Header::default(),
            &Session {
                sub: "@a:x".into(),
                admin: true,
                exp: now() + 60,
            },
            &key,
        )
        .unwrap();
        assert!(verify("segreto", &t).is_err());
    }
}
