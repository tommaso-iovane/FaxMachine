//! Token per le videochiamate sull'SFU LiveKit.
//! Ogni stanza Matrix corrisponde a una stanza LiveKit con lo stesso id;
//! ogni partecipante può pubblicare audio, video e la propria condivisione
//! schermo, quindi più utenti possono condividere lo schermo insieme.
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

use axum::{
    Json,
    extract::{Path, State},
};
use jsonwebtoken::{EncodingKey, Header, encode};
use serde::{Deserialize, Serialize};
use serde_json::json;
use shared::{CallParticipants, CallToken};
use tokio::sync::Notify;

use crate::{
    SharedState,
    auth::AuthUser,
    config::Config,
    error::{ApiError, ApiResult},
};

/// Vale solo per entrare: LiveKit rinnova da sé il token di chi è collegato (ogni 5 minuti),
/// quindi le chiamate lunghe e le riconnessioni non ne risentono.
const CALL_TOKEN_TTL_SECS: u64 = 10 * 60;
const LIVEKIT_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
struct VideoGrant {
    #[serde(skip_serializing_if = "String::is_empty")]
    room: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    room_join: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    room_admin: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    room_list: bool,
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

#[derive(Deserialize)]
struct LkRoom {
    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
struct LkRooms {
    #[serde(default)]
    rooms: Vec<LkRoom>,
}

/// Chiama un metodo dell'API server di LiveKit (`RoomService`) con i permessi `grant`.
async fn livekit(
    st: &SharedState,
    grant: VideoGrant,
    method: &str,
    body: &serde_json::Value,
) -> ApiResult<reqwest::Response> {
    let token = sign(&st.cfg, "fax-server".into(), String::new(), 60, grant)?;
    Ok(st
        .http
        .post(format!(
            "{}/twirp/livekit.RoomService/{method}",
            st.cfg.livekit_api_url
        ))
        .timeout(LIVEKIT_TIMEOUT)
        .bearer_auth(token)
        .json(body)
        .send()
        .await?)
}

fn room_admin(room_id: &str) -> VideoGrant {
    VideoGrant {
        room: room_id.to_string(),
        room_admin: true,
        ..Default::default()
    }
}

/// Identità (`mxid|nanos`) nella chiamata della stanza; nessuna se non è mai iniziata.
async fn identities(st: &SharedState, room_id: &str) -> ApiResult<Vec<String>> {
    let body = json!({ "room": room_id });
    let res = livekit(st, room_admin(room_id), "ListParticipants", &body).await?;
    if res.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(Vec::new());
    }
    if !res.status().is_success() {
        return Err(ApiError::Upstream(format!(
            "LiveKit ListParticipants: HTTP {}",
            res.status()
        )));
    }
    let list: LkList = res.json().await?;
    Ok(list.participants.into_iter().map(|p| p.identity).collect())
}

/// Chi è nella chiamata della stanza. Se LiveKit non risponde la lista è vuota: è
/// un'informazione accessoria.
pub async fn call_participants(
    State(st): State<SharedState>,
    user: AuthUser,
    Path(room_id): Path<String>,
) -> ApiResult<Json<CallParticipants>> {
    user.require_member(&st, &room_id).await?;
    let ids = identities(&st, &room_id).await.unwrap_or_else(|e| {
        tracing::warn!("partecipanti alla chiamata: {e}");
        Vec::new()
    });
    Ok(Json(CallParticipants {
        users: users_from_identities(ids.into_iter()),
    }))
}

// ---------------- uscita dei non membri ----------------

/// Ogni quanto si confrontano le chiamate attive con i membri delle stanze.
const GUARD_EVERY: Duration = Duration::from_secs(60);
/// Come sopra, finché un token emesso prima di un'uscita può essere ancora valido: LiveKit
/// non revoca i token, quindi chi è stato tolto può ricollegarsi fino alla scadenza.
const GUARD_EVERY_FAST: Duration = Duration::from_secs(5);

/// Segnala al controllo periodico che qualcuno è uscito da una stanza.
#[derive(Default)]
pub struct Guard {
    last_removal: Mutex<Option<Instant>>,
    wake: Notify,
}

/// L'MXID di un'identità LiveKit.
fn user_of(identity: &str) -> &str {
    identity.split('|').next().unwrap_or_default()
}

async fn remove(st: &SharedState, room_id: &str, identity: &str) {
    let body = json!({ "room": room_id, "identity": identity });
    match livekit(st, room_admin(room_id), "RemoveParticipant", &body).await {
        Ok(r) if r.status().is_success() => {
            tracing::info!(room = %room_id, %identity, "tolto dalla chiamata: non è più membro");
        }
        // Uscito nel frattempo.
        Ok(r) if r.status() == reqwest::StatusCode::NOT_FOUND => {}
        Ok(r) => tracing::warn!("LiveKit RemoveParticipant: HTTP {}", r.status()),
        Err(e) => tracing::warn!("LiveKit RemoveParticipant: {e}"),
    }
}

/// Toglie dalla chiamata della stanza tutti i dispositivi di chi ne è uscito.
pub async fn remove_user(st: &SharedState, room_id: &str, user_id: &str) {
    match identities(st, room_id).await {
        Ok(ids) => {
            for id in ids.iter().filter(|i| user_of(i) == user_id) {
                remove(st, room_id, id).await;
            }
        }
        Err(e) => tracing::warn!(room = %room_id, "uscita dalla chiamata: {e}"),
    }
    *st.calls.last_removal.lock().unwrap() = Some(Instant::now());
    st.calls.wake.notify_one();
}

/// Toglie dalle chiamate chi non è membro della stanza: copre le uscite avvenute a servizio
/// fermo e chi rientra con un token ancora valido.
async fn remove_strangers(st: &SharedState) -> ApiResult<()> {
    let grant = VideoGrant {
        room_list: true,
        ..Default::default()
    };
    let res = livekit(st, grant, "ListRooms", &json!({})).await?;
    if !res.status().is_success() {
        return Err(ApiError::Upstream(format!(
            "LiveKit ListRooms: HTTP {}",
            res.status()
        )));
    }
    let list: LkRooms = res.json().await?;
    for room in list.rooms.iter().filter(|r| r.name.starts_with('!')) {
        let ids = identities(st, &room.name).await?;
        if ids.is_empty() {
            continue;
        }
        // `None`: il bot non è più nella stanza e non può sapere chi ne fa parte.
        let Some(members) = st.hs.joined_members(&room.name).await? else {
            continue;
        };
        for id in ids
            .iter()
            .filter(|i| user_of(i).starts_with('@') && !members.contains(user_of(i)))
        {
            remove(st, &room.name, id).await;
        }
    }
    Ok(())
}

pub async fn run_guard(st: SharedState) {
    loop {
        if let Err(e) = remove_strangers(&st).await {
            tracing::warn!("controllo delle chiamate: {e}");
        }
        let recent = st
            .calls
            .last_removal
            .lock()
            .unwrap()
            .is_some_and(|t| t.elapsed().as_secs() < CALL_TOKEN_TTL_SECS + 60);
        if recent {
            tokio::time::sleep(GUARD_EVERY_FAST).await;
        } else {
            tokio::select! {
                _ = tokio::time::sleep(GUARD_EVERY) => {}
                _ = st.calls.wake.notified() => {}
            }
        }
    }
}

#[derive(Deserialize)]
struct LkTrack {
    #[serde(default)]
    sid: String,
    #[serde(default)]
    source: serde_json::Value,
    #[serde(default)]
    muted: bool,
}

#[derive(Deserialize)]
struct LkParticipantInfo {
    #[serde(default)]
    tracks: Vec<LkTrack>,
}

/// Il microfono nell'enum `TrackSource` di LiveKit (JSON: nome o numero).
fn is_microphone(source: &serde_json::Value) -> bool {
    source.as_str() == Some("MICROPHONE") || source.as_i64() == Some(2)
}

/// `POST /rooms/{room_id}/call/mute`: un moderatore della stanza spegne il microfono di
/// un partecipante per tutti (`RoomService/MutePublishedTrack`). Come in Discord o Meet,
/// l'interessato può riaccenderlo.
pub async fn mute_participant(
    State(st): State<SharedState>,
    user: AuthUser,
    Path(room_id): Path<String>,
    Json(req): Json<shared::MuteParticipantRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    user.require_member(&st, &room_id).await?;
    let target = user_of(&req.identity);
    if target == user.user_id {
        return Err(ApiError::BadRequest("per te usa il tuo microfono".into()));
    }
    // Un moderatore non silenzia chi ha un livello pari o superiore.
    if !st
        .hs
        .room_power(&room_id)
        .await?
        .can_moderate(&user.user_id, target)
    {
        return Err(ApiError::Forbidden);
    }
    let body = json!({ "room": room_id, "identity": req.identity });
    let res = livekit(&st, room_admin(&room_id), "GetParticipant", &body).await?;
    if !res.status().is_success() {
        return Err(ApiError::BadRequest(
            "partecipante non più in chiamata".into(),
        ));
    }
    let info: LkParticipantInfo = res.json().await?;
    let mut muted = 0;
    for t in info
        .tracks
        .iter()
        .filter(|t| is_microphone(&t.source) && !t.muted)
    {
        let body = json!({
            "room": room_id,
            "identity": req.identity,
            "track_sid": t.sid,
            "muted": true,
        });
        let r = livekit(&st, room_admin(&room_id), "MutePublishedTrack", &body).await?;
        if !r.status().is_success() {
            return Err(ApiError::Upstream(format!(
                "LiveKit MutePublishedTrack: HTTP {}",
                r.status()
            )));
        }
        muted += 1;
    }
    tracing::info!(room = %room_id, by = %user.user_id, target = %req.identity, muted, "microfono spento da un moderatore");
    Ok(Json(json!({ "muted": muted })))
}

/// Ricava gli MXID distinti dalle identità LiveKit `mxid|nanos`.
fn users_from_identities(ids: impl Iterator<Item = String>) -> Vec<String> {
    let mut users: Vec<String> = Vec::new();
    for id in ids {
        let mxid = user_of(&id);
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
