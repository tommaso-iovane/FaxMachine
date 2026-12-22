//! Loop di sync del bot: accetta gli inviti nelle stanze e fa valere le uscite.
//!
//! Chi esce o viene espulso da una stanza, anche da un altro client Matrix, lascia la
//! chiamata e i canali della stanza: il client che espelle può non farlo (o fallire).
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use reqwest::Method;
use serde_json::{Value, json};

use crate::{
    SharedState, calls,
    error::ApiResult,
    homeserver::{enc, state_path},
};

/// Tentativi per un invito che non riesce (circa mezz'ora in tutto).
const INVITE_TRIES: u32 = 10;

/// Risposta a un invito (entrare o rifiutare) non ancora riuscita.
struct Pending {
    path: String,
    tries: u32,
    at: Instant,
}

/// Attesa prima del tentativo successivo: 5 s, 10 s, 20 s… fino a 5 minuti.
fn backoff(tries: u32) -> Duration {
    Duration::from_secs((5u64 << tries.saturating_sub(1).min(10)).min(300))
}

pub async fn run(st: SharedState) {
    // Continuwuity ignora `types` nella timeline: gli eventi si filtrano qui. Se la timeline
    // è troncata, i cambi dei membri arrivano comunque in `state`.
    let filter = json!({
        "room": {
            "timeline": { "limit": 20 },
            "state": { "types": ["m.room.member"], "lazy_load_members": true },
            "ephemeral": { "types": [] },
            "account_data": { "types": [] },
        },
        "presence": { "types": [] }, "account_data": { "types": [] }
    })
    .to_string();
    let mut since: Option<String> = None;
    let mut pending: HashMap<String, Pending> = HashMap::new();
    loop {
        let timeout = if pending.is_empty() { 30_000 } else { 5_000 };
        let mut path = format!(
            "/_matrix/client/v3/sync?timeout={timeout}&filter={}",
            enc(&filter)
        );
        if let Some(s) = &since {
            path.push_str(&format!("&since={}", enc(s)));
        }
        match st.hs.bot_json(Method::GET, &path, None).await {
            Ok(v) => {
                st.hs.mark_synced();
                // La prima sync è lo stato attuale, non una serie di cambiamenti.
                if since.is_some() {
                    handle_leaves(&st, &v);
                }
                since = v["next_batch"].as_str().map(str::to_string);
                for (room_id, path) in invites(&st, &v) {
                    let at = Instant::now();
                    pending.insert(room_id, Pending { path, tries: 0, at });
                }
            }
            Err(e) => {
                tracing::warn!("bot sync: {e}");
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        }
        answer_invites(&st, &mut pending).await;
    }
}

/// Inviti ricevuti dal bot, con la richiesta da fare: entra nelle stanze degli utenti
/// locali e rifiuta gli altri.
fn invites(st: &SharedState, sync: &Value) -> Vec<(String, String)> {
    let Some(rooms) = sync["rooms"]["invite"].as_object() else {
        return Vec::new();
    };
    rooms
        .iter()
        .map(|(room_id, data)| {
            let inviter = data["invite_state"]["events"]
                .as_array()
                .and_then(|evs| {
                    evs.iter().find(|e| {
                        e["type"] == "m.room.member"
                            && e["state_key"].as_str() == Some(st.hs.bot_user_id.as_str())
                    })
                })
                .and_then(|e| e["sender"].as_str())
                .unwrap_or_default();
            let action = if st.hs.is_local(inviter) {
                tracing::info!(%room_id, %inviter, "bot: entro nella stanza");
                "join"
            } else {
                tracing::warn!(%room_id, %inviter, "bot: invito esterno rifiutato");
                "leave"
            };
            let path = format!("/_matrix/client/v3/rooms/{}/{action}", enc(room_id));
            (room_id.clone(), path)
        })
        .collect()
}

/// Esegue le risposte agli inviti in scadenza; quelle fallite si ritentano più avanti.
async fn answer_invites(st: &SharedState, pending: &mut HashMap<String, Pending>) {
    let due: Vec<String> = pending
        .iter()
        .filter(|(_, p)| p.at <= Instant::now())
        .map(|(r, _)| r.clone())
        .collect();
    for room_id in due {
        let Some(mut p) = pending.remove(&room_id) else {
            continue;
        };
        let Err(e) = st
            .hs
            .bot_json(Method::POST, &p.path, Some(&json!({})))
            .await
        else {
            continue;
        };
        p.tries += 1;
        if p.tries >= INVITE_TRIES {
            tracing::error!("bot: invito a {room_id} abbandonato: {e}");
            continue;
        }
        let wait = backoff(p.tries);
        tracing::warn!(
            "bot: invito a {room_id}: {e}; riprovo tra {} s",
            wait.as_secs()
        );
        p.at = Instant::now() + wait;
        pending.insert(room_id, p);
    }
}

/// Utenti usciti (o espulsi) in un blocco di `rooms.join` della sync: conta l'ultimo stato
/// di ognuno, così chi è già rientrato non viene toccato.
fn left_users(room: &Value) -> Vec<String> {
    let mut last: HashMap<&str, bool> = HashMap::new();
    let events = [&room["state"]["events"], &room["timeline"]["events"]];
    for ev in events.into_iter().filter_map(Value::as_array).flatten() {
        if ev["type"] == "m.room.member"
            && let Some(user) = ev["state_key"].as_str()
        {
            let out = matches!(ev["content"]["membership"].as_str(), Some("leave" | "ban"));
            last.insert(user, out);
        }
    }
    last.into_iter()
        .filter(|(_, out)| *out)
        .map(|(u, _)| u.to_string())
        .collect()
}

/// I membri possono essere cambiati. `state` contiene anche i membri che hanno scritto (*lazy
/// loading*), quindi da solo conta solo per le uscite o con la timeline troncata.
fn members_changed(room: &Value) -> bool {
    room["timeline"]["limited"] == true
        || room["timeline"]["events"]
            .as_array()
            .is_some_and(|evs| evs.iter().any(|e| e["type"] == "m.room.member"))
        || !left_users(room).is_empty()
}

fn handle_leaves(st: &SharedState, sync: &Value) {
    let Some(rooms) = sync["rooms"]["join"].as_object() else {
        return;
    };
    for (room_id, data) in rooms {
        if members_changed(data) {
            st.hs.forget_members(room_id);
        }
        for user in left_users(data)
            .into_iter()
            .filter(|u| *u != st.hs.bot_user_id)
        {
            let (st, room_id) = (st.clone(), room_id.clone());
            // A parte: LiveKit lento o fermo non deve bloccare la sync.
            tokio::spawn(async move {
                calls::remove_user(&st, &room_id, &user).await;
                if let Err(e) = leave_channels(&st, &room_id, &user).await {
                    tracing::warn!(room = %room_id, %user, "uscita dai canali: {e}");
                }
            });
        }
    }
}

/// Toglie dai canali della stanza chi ne è uscito.
async fn leave_channels(st: &SharedState, room_id: &str, user: &str) -> ApiResult<()> {
    let path = format!("/_matrix/client/v3/rooms/{}/state", enc(room_id));
    let state = st.hs.bot_json(Method::GET, &path, None).await?;
    let linked = |v: &Value| v["via"].as_array().is_some_and(|a| !a.is_empty());
    let children: Vec<&str> = state
        .as_array()
        .into_iter()
        .flatten()
        .filter(|e| e["type"] == "m.space.child" && linked(&e["content"]))
        .filter_map(|e| e["state_key"].as_str())
        .collect();
    if children.is_empty() || st.hs.is_joined(room_id, user).await? {
        return Ok(());
    }
    for child in children {
        // Il collegamento deve essere reciproco: chi modera una stanza può indicarne come
        // canale una qualsiasi, e il bot non deve espellere per conto suo da stanze altrui.
        let parent = state_path(child, "m.space.parent", room_id);
        let ours = match st.hs.state_opt(&parent).await {
            Ok(p) => p.is_some_and(|p| linked(&p)),
            Err(_) => false, // il bot non è nel canale
        };
        if !ours || !st.hs.is_joined(child, user).await.unwrap_or(false) {
            continue;
        }
        let path = format!("/_matrix/client/v3/rooms/{}/kick", enc(child));
        let body = json!({ "user_id": user, "reason": "uscito dalla stanza" });
        match st.hs.bot_json(Method::POST, &path, Some(&body)).await {
            Ok(_) => tracing::info!(room = %room_id, channel = %child, %user, "tolto dal canale"),
            Err(e) => tracing::warn!(channel = %child, %user, "non tolto dal canale: {e}"),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uscite_dalla_sync() {
        let m = |u: &str, s: &str| json!({ "type": "m.room.member", "state_key": u, "content": { "membership": s } });
        let room = json!({
            "state": { "events": [m("@a:x", "leave"), m("@b:x", "leave")] },
            "timeline": { "limited": true, "events": [
                m("@b:x", "join"), m("@c:x", "ban"),
                { "type": "m.room.message", "content": {} },
            ] },
        });
        let mut out = left_users(&room);
        out.sort();
        assert_eq!(out, ["@a:x", "@c:x"], "@b è rientrato");
        assert!(members_changed(&room));
        let chat = json!({ "state": { "events": [m("@a:x", "join")] },
            "timeline": { "events": [{ "type": "m.room.message", "content": {} }] } });
        assert!(!members_changed(&chat), "un messaggio non cambia i membri");
    }

    #[test]
    fn attese_crescenti() {
        assert_eq!(backoff(1).as_secs(), 5);
        assert_eq!(backoff(2).as_secs(), 10);
        assert_eq!(backoff(50).as_secs(), 300);
    }
}
