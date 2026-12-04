//! Token per le videochiamate sull'SFU LiveKit.
//! Ogni stanza Matrix corrisponde a una stanza LiveKit con lo stesso id;
//! ogni partecipante può pubblicare audio, video e la propria condivisione
//! schermo, quindi più utenti possono condividere lo schermo insieme.
use std::{sync::OnceLock, time::Duration};

use axum::{
    Json,
    extract::{Path, State},
};
use jsonwebtoken::{EncodingKey, Header, encode};
use serde::{Deserialize, Serialize};
use shared::{CallParticipants, CallToken};

use crate::{
    SharedState,
    auth::AuthUser,
    config::Config,
    error::{ApiError, ApiResult},
};

const CALL_TOKEN_TTL_SECS: u64 = 6 * 3600;

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
struct VideoGrant {
    room: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    room_join: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    room_admin: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    can_publish: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    can_subscribe: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    can_publish_data: bool,
    /// Serve per gli attributi del partecipante (es. «mano alzata»).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    can_update_own_metadata: bool,
}

#[derive(Serialize)]
struct LiveKitClaims {
    iss: String,
    sub: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    name: String,
    nbf: u64,
    exp: u64,
    video: VideoGrant,
}

fn now() -> Duration {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
}

fn sign(cfg: &Config, sub: String, name: String, ttl: u64, video: VideoGrant) -> ApiResult<String> {
    let now = now().as_secs();
    let claims = LiveKitClaims {
        iss: cfg.livekit_api_key.clone(),
        sub,
        name,
        nbf: now.saturating_sub(10),
        exp: now + ttl,
        video,
    };
    let key = EncodingKey::from_secret(cfg.livekit_api_secret.as_bytes())
        .map_err(|e| ApiError::Internal(e.into()))?;
    encode(&Header::default(), &claims, &key).map_err(|e| ApiError::Internal(e.into()))
}

pub async fn call_token(
    State(st): State<SharedState>,
    user: AuthUser,
    Path(room_id): Path<String>,
) -> ApiResult<Json<CallToken>> {
    user.require_member(&st, &room_id).await?;
    // L'identità deve essere unica per connessione: lo stesso utente può
    // collegarsi da più dispositivi.
    let identity = format!("{}|{}", user.user_id, now().as_nanos());
    let token = sign(
        &st.cfg,
        identity,
        user.user_id.clone(),
        CALL_TOKEN_TTL_SECS,
        VideoGrant {
            room: room_id.clone(),
            room_join: true,
            can_publish: true,
            can_subscribe: true,
            can_publish_data: true,
            can_update_own_metadata: true,
            ..Default::default()
        },
    )?;
    Ok(Json(CallToken {
        url: st.cfg.livekit_url.clone(),
        token,
        room: room_id,
    }))
}

#[derive(Deserialize)]
struct LkParticipant {
    #[serde(default)]
    identity: String,
}

#[derive(Deserialize)]
struct LkList {
    #[serde(default)]
    participants: Vec<LkParticipant>,
}

fn http() -> &'static reqwest::Client {
    static HTTP: OnceLock<reqwest::Client> = OnceLock::new();
    HTTP.get_or_init(|| {
        reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
            .expect("client HTTP")
    })
}

/// Chi è nella chiamata della stanza, letto dall'API server di LiveKit
/// (`RoomService/ListParticipants`). Se LiveKit non risponde, o la stanza
/// LiveKit non esiste ancora, la lista è vuota: è un'informazione accessoria.
pub async fn call_participants(
    State(st): State<SharedState>,
    user: AuthUser,
    Path(room_id): Path<String>,
) -> ApiResult<Json<CallParticipants>> {
    user.require_member(&st, &room_id).await?;
    let token = sign(
        &st.cfg,
        "fax-server".into(),
        String::new(),
        60,
        VideoGrant {
            room: room_id.clone(),
            room_admin: true,
            ..Default::default()
        },
    )?;
    let res = http()
        .post(format!(
            "{}/twirp/livekit.RoomService/ListParticipants",
            st.cfg.livekit_api_url
        ))
        .bearer_auth(token)
        .json(&serde_json::json!({ "room": room_id }))
        .send()
        .await;
    let list = match res {
        Ok(r) if r.status().is_success() => r.json::<LkList>().await.unwrap_or(LkList {
            participants: Vec::new(),
        }),
        Ok(r) => {
            // «not_found» se nessuno è ancora entrato: non è un errore.
            if r.status() != reqwest::StatusCode::NOT_FOUND {
                tracing::warn!("LiveKit ListParticipants: HTTP {}", r.status());
            }
            LkList {
                participants: Vec::new(),
            }
        }
        Err(e) => {
            tracing::warn!("LiveKit non raggiungibile: {e}");
            LkList {
                participants: Vec::new(),
            }
        }
    };
    Ok(Json(CallParticipants {
        users: users_from_identities(list.participants.into_iter().map(|p| p.identity)),
    }))
}

/// Ricava gli MXID distinti dalle identità LiveKit `mxid|nanos`.
fn users_from_identities(ids: impl Iterator<Item = String>) -> Vec<String> {
    let mut users: Vec<String> = Vec::new();
    for id in ids {
        let mxid = id.split('|').next().unwrap_or_default();
        if mxid.starts_with('@') && !users.iter().any(|u| u == mxid) {
            users.push(mxid.to_string());
        }
    }
    users
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identita_deduplicate() {
        let ids = ["@a:x|1", "@b:x|2", "@a:x|3", "fax-server", "@c:x"]
            .into_iter()
            .map(String::from);
        assert_eq!(users_from_identities(ids), ["@a:x", "@b:x", "@c:x"]);
    }
}
