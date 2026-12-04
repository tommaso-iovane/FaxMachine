//! Integrazione con matrix-rust-sdk: login, sync, timeline e gestione stanze.
use std::{future::IntoFuture, time::Duration};

use futures::channel::mpsc::UnboundedSender;
use matrix_sdk::{
    Client, Room, RoomMemberships,
    config::SyncSettings,
    room::MessagesOptions,
    ruma::{
        OwnedDeviceId, OwnedUserId, TransactionId, UserId,
        api::client::{
            filter::{Filter, FilterDefinition, RoomEventFilter},
            room::{
                Visibility, create_room::v3::Request as CreateRoomRequest,
                create_room::v3::RoomPreset,
            },
            sync::sync_events::v3::Filter as SyncFilter,
            uiaa,
        },
        api::error::ErrorKind,
        events::{
            AnySyncTimelineEvent, Mentions,
            room::{
                message::{FormattedBody, RoomMessageEventContent},
                power_levels::UserPowerLevel,
            },
        },
        serde::Raw,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use shared::BOARD_POST_EVENT_TYPE;

use crate::persist::{self, SavedSession};

/// Converte gli errori di matrix-sdk (non `Send` su wasm) in `anyhow::Error`.
pub trait Mx<T> {
    fn mx(self) -> anyhow::Result<T>;
}

impl<T, E: std::fmt::Display> Mx<T> for Result<T, E> {
    fn mx(self) -> anyhow::Result<T> {
        self.map_err(|e| anyhow::anyhow!("{e}"))
    }
}

pub const BOARD_COMMENT_EVENT_TYPE: &str = "it.faxmachine.board.comment";
/// Campo custom di `m.room.message` che descrive un file condiviso in chat.
pub const CHAT_FILE_KEY: &str = "it.faxmachine.file";
/// Cartella (nei file della stanza) dove finiscono i file condivisi in chat.
pub const CHAT_FOLDER: &str = "__chat";
/// Cartella (nei file della stanza) dove finiscono gli allegati dei post della bacheca.
pub const POSTS_FOLDER: &str = "__posts";

/// File condiviso in chat: sta nella cartella S3 della stanza, sotto `__chat/`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChatFile {
    /// Percorso relativo alla cartella file della stanza.
    pub path: String,
    pub name: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub mimetype: Option<String>,
    /// Dimensioni in pixel (solo immagini): servono a riservare lo spazio prima del caricamento.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub w: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub h: Option<u32>,
    /// Anteprima ridotta (immagini grandi): percorso nella cartella della stanza.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumb: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MediaKind {
    Image,
    Video,
    Audio,
}

impl ChatFile {
    /// Crea il descrittore di un file appena caricato; per le immagini legge le
    /// dimensioni dall'intestazione, senza decodificarle.
    pub fn new(path: String, name: String, mimetype: Option<String>, bytes: &[u8]) -> Self {
        let mut f = ChatFile {
            path,
            name,
            size: bytes.len() as u64,
            mimetype,
            w: None,
            h: None,
            thumb: None,
        };
        if f.media() == Some(MediaKind::Image)
            && let Ok(d) = imagesize::blob_size(bytes)
            && d.width > 0
            && d.height > 0
        {
            f.w = u32::try_from(d.width).ok();
            f.h = u32::try_from(d.height).ok();
        }
        f
    }

    /// Tipo di media riproducibile in chat, dal MIME type o dall'estensione.
    pub fn media(&self) -> Option<MediaKind> {
        let mt = self.mimetype.as_deref().unwrap_or("").to_ascii_lowercase();
        let ext = self
            .name
            .rsplit_once('.')
            .map(|(_, e)| e.to_ascii_lowercase())
            .unwrap_or_default();
        if mt.starts_with("image/")
            || ["png", "jpg", "jpeg", "gif", "webp", "avif", "bmp", "svg"].contains(&ext.as_str())
        {
            Some(MediaKind::Image)
        } else if mt.starts_with("video/")
            || ["mp4", "webm", "mov", "m4v", "ogv"].contains(&ext.as_str())
        {
            Some(MediaKind::Video)
        } else if mt.starts_with("audio/")
            || ["mp3", "ogg", "oga", "opus", "wav", "m4a", "aac", "flac"].contains(&ext.as_str())
        {
            Some(MediaKind::Audio)
        } else {
            None
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ItemKind {
    Message {
        body: String,
        /// MXID menzionati (`m.mentions.user_ids`).
        mentions: Vec<String>,
        file: Option<ChatFile>,
    },
    Post {
        title: String,
        /// Sorgente markdown.
        body: String,
        /// Allegati, caricati nella cartella `__posts/` della stanza.
        files: Vec<ChatFile>,
    },
    Comment {
        post_id: String,
        body: String,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct TimelineItem {
    pub room_id: String,
    pub event_id: String,
    pub sender: String,
    pub ts: u64,
    pub kind: ItemKind,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RoomInfo {
    pub room_id: String,
    pub name: String,
    pub topic: Option<String>,
    pub invited: bool,
    /// Messaggio diretto: MXID dell'altra persona (il bot di servizio è escluso).
    pub dm: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MemberInfo {
    pub user_id: String,
    pub name: String,
    pub power: i64,
}

/// Eventi che i task Matrix inviano alla UI.
pub enum AppEvent {
    RoomsChanged,
    /// La sync è tornata a rispondere (`true`) o non riesce a raggiungere il server.
    Online(bool),
    /// La sync ha saltato eventi della stanza: la cronologia in cache ha un buco.
    Gap(String),
    Timeline(Box<TimelineItem>),
    SyncError(String),
}

// ---------------- client ----------------

fn new_store_id() -> String {
    format!("{:x}", js_now_ms())
}

fn js_now_ms() -> u64 {
    #[cfg(target_arch = "wasm32")]
    {
        js_sys_now()
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64
    }
}

#[cfg(target_arch = "wasm32")]
fn js_sys_now() -> u64 {
    js_sys::Date::now() as u64
}

async fn build_client(homeserver: &str, store_id: &str) -> anyhow::Result<Client> {
    let builder = Client::builder().homeserver_url(homeserver);
    #[cfg(not(target_arch = "wasm32"))]
    let builder = builder.sqlite_store(persist::data_dir().join("store").join(store_id), None);
    #[cfg(target_arch = "wasm32")]
    let builder = builder.indexeddb_store(&format!("fax-machine-{store_id}"), None);
    builder.build().await.mx()
}

pub async fn login(
    homeserver: &str,
    api_url: &str,
    username: &str,
    password: &str,
) -> anyhow::Result<(Client, SavedSession)> {
    let store_id = new_store_id();
    let client = build_client(homeserver, &store_id).await.mx()?;
    client
        .matrix_auth()
        .login_username(username, password)
        .initial_device_display_name("Fax Machine")
        .await
        .mx()?;
    let session = client
        .matrix_auth()
        .session()
        .ok_or_else(|| anyhow::anyhow!("sessione assente dopo il login"))?;
    let saved = SavedSession {
        homeserver: homeserver.to_string(),
        api_url: api_url.to_string(),
        store_id,
        session,
    };
    persist::save(&saved);
    Ok((client, saved))
}

pub async fn restore(saved: &SavedSession) -> anyhow::Result<Client> {
    let client = build_client(&saved.homeserver, &saved.store_id)
        .await
        .mx()?;
    client.restore_session(saved.session.clone()).await.mx()?;
    Ok(client)
}

pub async fn logout(client: &Client) {
    let _ = client.matrix_auth().logout().await;
    persist::clear();
}

// ---------------- sync ----------------

fn parse_event(room_id: &str, raw: &Raw<AnySyncTimelineEvent>) -> Option<TimelineItem> {
    let v: Value = raw.deserialize_as().ok()?;
    let ty = v["type"].as_str()?;
    let content = &v["content"];
    let kind = match ty {
        "m.room.message" => ItemKind::Message {
            body: content["body"].as_str()?.to_string(),
            mentions: content["m.mentions"]["user_ids"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|u| u.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default(),
            file: serde_json::from_value(content[CHAT_FILE_KEY].clone()).ok(),
        },
        BOARD_POST_EVENT_TYPE => ItemKind::Post {
            title: content["title"].as_str().unwrap_or_default().to_string(),
            body: content["body"].as_str().unwrap_or_default().to_string(),
            files: serde_json::from_value(content["files"].clone()).unwrap_or_default(),
        },
        BOARD_COMMENT_EVENT_TYPE => ItemKind::Comment {
            post_id: content["m.relates_to"]["event_id"].as_str()?.to_string(),
            body: content["body"].as_str().unwrap_or_default().to_string(),
        },
        _ => return None,
    };
    Some(TimelineItem {
        room_id: room_id.to_string(),
        event_id: v["event_id"].as_str()?.to_string(),
        sender: v["sender"].as_str()?.to_string(),
        ts: v["origin_server_ts"].as_u64().unwrap_or(0),
        kind,
    })
}

/// Attesa massima di una sync long-poll lato server.
const SYNC_TIMEOUT: Duration = Duration::from_secs(30);
/// Margine oltre il long-poll: oltre questo la richiesta è considerata appesa (su wasm
/// matrix-sdk non applica timeout, e una connessione mobile morta non chiude mai il fetch).
const SYNC_GRACE: Duration = Duration::from_secs(25);
/// Attesa massima tra due tentativi quando la rete non risponde.
const MAX_BACKOFF: Duration = Duration::from_secs(20);

/// Filtro di sync: niente presenza né eventi effimeri (digitazione, ricevute di lettura),
/// che l'app non mostra ma che sveglierebbero la sync a ogni cambiamento.
fn sync_filter() -> FilterDefinition {
    let mut f = FilterDefinition::default();
    f.presence = Filter::ignore_all();
    f.room.ephemeral = RoomEventFilter::ignore_all();
    f.room.timeline.limit = Some(SYNC_TIMELINE_LIMIT.into());
    f
}

/// Eventi per stanza in ogni risposta di sync: se ne arrivano di più la timeline è
/// «limitata» e la cronologia della stanza va ricaricata (vedi `AppEvent::Gap`).
const SYNC_TIMELINE_LIMIT: u32 = 20;

/// Registra gli handler e avvia il loop di sync. Non si ferma per gli errori di rete:
/// riprova con un'attesa crescente e segnala lo stato della connessione con
/// `AppEvent::Online`. Esce solo se il server rifiuta la sessione.
pub async fn run_sync(client: Client, tx: UnboundedSender<AppEvent>) {
    let tx_ev = tx.clone();
    client.add_event_handler(move |ev: Raw<AnySyncTimelineEvent>, room: Room| {
        let tx = tx_ev.clone();
        async move {
            if let Some(item) = parse_event(room.room_id().as_str(), &ev) {
                let _ = tx.unbounded_send(AppEvent::Timeline(Box::new(item)));
            }
        }
    });

    // Le stanze sono già nello store locale: si mostrano subito, senza aspettare che la
    // prima sync attraversi una rete lenta.
    let _ = tx.unbounded_send(AppEvent::RoomsChanged);

    let mut filter_id: Option<String> = None;
    let mut backoff = Duration::from_secs(1);
    let mut online: Option<bool> = None;
    let mut set_online = |v: bool| {
        if online != Some(v) {
            online = Some(v);
            let _ = tx.unbounded_send(AppEvent::Online(v));
        }
    };
    loop {
        // Il filtro si carica una volta sola: nelle richieste viaggia solo il suo id.
        if filter_id.is_none() {
            match client
                .get_or_upload_filter("fax-machine-sync-v1", sync_filter())
                .await
            {
                Ok(id) => filter_id = Some(id),
                Err(e) if is_session_error(&e) => {
                    let _ = tx.unbounded_send(AppEvent::SyncError(e.to_string()));
                    return;
                }
                Err(e) => tracing::warn!("filtro di sync non caricato: {e}"),
            }
        }
        let mut settings = SyncSettings::default().timeout(SYNC_TIMEOUT);
        if let Some(id) = &filter_id {
            settings = settings.filter(SyncFilter::FilterId(id.clone()));
        }
        match matrix_sdk::timeout::timeout(client.sync_once(settings), SYNC_TIMEOUT + SYNC_GRACE)
            .await
        {
            Ok(Ok(resp)) => {
                backoff = Duration::from_secs(1);
                set_online(true);
                for (room_id, update) in &resp.rooms.joined {
                    if update.timeline.limited {
                        let _ = tx.unbounded_send(AppEvent::Gap(room_id.to_string()));
                    }
                }
                let _ = tx.unbounded_send(AppEvent::RoomsChanged);
            }
            Ok(Err(e)) if is_session_error(&e) => {
                let _ = tx.unbounded_send(AppEvent::SyncError(e.to_string()));
                return;
            }
            res => {
                if let Ok(Err(e)) = res {
                    tracing::warn!("sync fallita, nuovo tentativo tra {backoff:?}: {e}");
                }
                set_online(false);
                matrix_sdk::sleep::sleep(backoff).await;
                backoff = (backoff * 2).min(MAX_BACKOFF);
            }
        }
    }
}

/// Il server ha invalidato la sessione: inutile riprovare.
fn is_session_error(e: &matrix_sdk::Error) -> bool {
    matches!(e.client_api_error_kind(), Some(ErrorKind::UnknownToken(_)))
}

/// Invia un evento riprovando sugli errori di rete con lo stesso transaction id, così
/// il server lo registra una volta sola anche se una risposta va persa. Su wasm
/// matrix-sdk non riprova da solo.
async fn send_raw_retry(room: &Room, ty: &str, content: Value) -> anyhow::Result<()> {
    let txn = TransactionId::new();
    let mut wait = Duration::from_secs(1);
    for attempt in 1.. {
        let res = matrix_sdk::timeout::timeout(
            room.send_raw(ty, content.clone())
                .with_transaction_id(&txn)
                .into_future(),
            Duration::from_secs(30),
        )
        .await;
        match res {
            Ok(Ok(_)) => return Ok(()),
            Ok(Err(e)) if e.client_api_error_kind().is_some() || attempt >= 4 => {
                return Err(anyhow::anyhow!("{e}"));
            }
            Err(_) if attempt >= 4 => anyhow::bail!("invio non riuscito: la rete non risponde"),
            _ => {
                matrix_sdk::sleep::sleep(wait).await;
                wait *= 2;
            }
        }
    }
    unreachable!()
}

// ---------------- stanze ----------------

/// Elenco delle stanze e dei messaggi diretti. `bot` è l'account di servizio del
/// backend: è membro anche dei messaggi diretti, ma non conta come interlocutore.
pub async fn room_list(client: &Client, bot: Option<&str>) -> Vec<RoomInfo> {
    let mut out = Vec::new();
    for (room, invited) in client
        .joined_rooms()
        .into_iter()
        .map(|r| (r, false))
        .chain(client.invited_rooms().into_iter().map(|r| (r, true)))
    {
        let (dm, dm_name) = dm_partner(&room, invited, bot).await.unzip();
        let name = match dm_name {
            Some(n) => n,
            None => room
                .display_name()
                .await
                .map(|n| n.to_string())
                .unwrap_or_else(|_| room.room_id().to_string()),
        };
        out.push(RoomInfo {
            room_id: room.room_id().to_string(),
            name,
            topic: room.topic(),
            invited,
            dm,
        });
    }
    out.sort_by(|a, b| {
        b.invited
            .cmp(&a.invited)
            .then(a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    out
}

/// Se la stanza è un messaggio diretto, restituisce MXID e nome dell'altra persona.
async fn dm_partner(room: &Room, invited: bool, bot: Option<&str>) -> Option<(String, String)> {
    if !room.is_direct().await.unwrap_or(false) {
        return None;
    }
    if invited {
        let inv = room.invite_details().await.ok()?;
        let name = inv
            .inviter
            .as_ref()
            .and_then(|m| m.display_name().map(str::to_string))
            .unwrap_or_else(|| inv.inviter_id.localpart().to_string());
        return Some((inv.inviter_id.to_string(), name));
    }
    let me = room.own_user_id();
    let mut targets: Vec<OwnedUserId> = room
        .direct_targets()
        .into_iter()
        .filter_map(|t| t.into_user_id())
        .filter(|u| u != me && Some(u.as_str()) != bot)
        .collect();
    targets.sort();
    let uid = targets.into_iter().next()?;
    let name = match room.get_member_no_sync(&uid).await {
        Ok(Some(m)) => m.display_name().unwrap_or(uid.localpart()).to_string(),
        _ => uid.localpart().to_string(),
    };
    Some((uid.to_string(), name))
}

/// Apre il messaggio diretto con `user_id`, creandolo se non esiste ancora.
/// Il bot di servizio viene invitato a parte (non come destinatario del DM), perché il
/// backend deve essere membro della stanza per file e chiamate.
pub async fn open_dm(client: &Client, user_id: &str, bot: Option<&str>) -> anyhow::Result<String> {
    let uid = UserId::parse(user_id.trim())?;
    if client.user_id() == Some(&*uid) {
        anyhow::bail!("non puoi scrivere a te stesso");
    }
    for room in client.joined_rooms() {
        if let Some((partner, _)) = dm_partner(&room, false, bot).await
            && partner == uid.as_str()
        {
            return Ok(room.room_id().to_string());
        }
    }
    let mut req = CreateRoomRequest::new();
    req.is_direct = true;
    req.preset = Some(RoomPreset::TrustedPrivateChat);
    req.visibility = Visibility::Private;
    req.invite = vec![uid];
    let room = client.create_room(req).await.mx()?;
    if let Some(bot) = bot.and_then(|b| UserId::parse(b).ok()) {
        room.invite_user_by_id(&bot).await.mx()?;
    }
    Ok(room.room_id().to_string())
}

/// Cerca utenti nella directory del server (per avviare un messaggio diretto).
pub async fn search_users(client: &Client, term: &str) -> anyhow::Result<Vec<MemberInfo>> {
    let resp = client.search_users(term, 20).await.mx()?;
    Ok(resp
        .results
        .into_iter()
        // `@conduit` è l'utente interno di Continuwuity, non una persona.
        .filter(|u| u.user_id.localpart() != "conduit")
        .map(|u| MemberInfo {
            name: u
                .display_name
                .unwrap_or_else(|| u.user_id.localpart().to_string()),
            user_id: u.user_id.to_string(),
            power: 0,
        })
        .collect())
}

pub fn room(client: &Client, room_id: &str) -> anyhow::Result<Room> {
    let id = matrix_sdk::ruma::RoomId::parse(room_id)?;
    client
        .get_room(&id)
        .ok_or_else(|| anyhow::anyhow!("stanza non trovata"))
}

pub async fn create_room(
    client: &Client,
    name: &str,
    topic: &str,
    invites: &[String],
    encrypted: bool,
) -> anyhow::Result<String> {
    let mut req = CreateRoomRequest::new();
    req.name = Some(name.to_string());
    if !topic.is_empty() {
        req.topic = Some(topic.to_string());
    }
    req.preset = Some(RoomPreset::PrivateChat);
    req.visibility = Visibility::Private;
    req.invite = invites
        .iter()
        .filter_map(|u| UserId::parse(u.trim()).ok())
        .collect::<Vec<OwnedUserId>>();
    let room = client.create_room(req).await.mx()?;
    if encrypted {
        room.enable_encryption().await.mx()?;
    }
    Ok(room.room_id().to_string())
}

/// Carica la cronologia filtrata per tipo di evento (chat o bacheca).
pub async fn load_history(
    room: &Room,
    types: &[&str],
    limit: u32,
) -> anyhow::Result<Vec<TimelineItem>> {
    let mut filter = RoomEventFilter::default();
    filter.types = Some(types.iter().map(|s| s.to_string()).collect());
    let mut opts = MessagesOptions::backward();
    opts.filter = filter;
    opts.limit = limit.into();
    // Su wasm la richiesta non ha timeout: senza, una connessione morta la lascerebbe
    // appesa per sempre e la stanza non si caricherebbe più.
    let msgs = matrix_sdk::timeout::timeout(room.messages(opts), Duration::from_secs(45))
        .await
        .map_err(|_| anyhow::anyhow!("la rete non risponde"))?
        .mx()?;
    let rid = room.room_id().to_string();
    let mut items: Vec<_> = msgs
        .chunk
        .iter()
        .filter_map(|ev| parse_event(&rid, ev.raw()))
        .collect();
    items.reverse();
    Ok(items)
}

/// Invia un messaggio markdown. Le occorrenze `@localpart` di membri della stanza
/// diventano menzioni (`m.mentions`) e, nel corpo HTML, link `matrix.to` (pill).
pub async fn send_text(room: &Room, body: &str, members: &[MemberInfo]) -> anyhow::Result<()> {
    let localparts: Vec<String> = members
        .iter()
        .map(|m| crate::ui::short_name(&m.user_id))
        .collect();
    let lps: Vec<&str> = localparts.iter().map(String::as_str).collect();
    let found = crate::markdown::find_mentions(body, &lps);

    let mut md = String::with_capacity(body.len());
    let mut ids: Vec<OwnedUserId> = Vec::new();
    let mut pos = 0;
    for (start, end, idx) in found {
        let uid = &members[idx].user_id;
        md.push_str(&body[pos..start]);
        md.push_str(&format!(
            "[{}](https://matrix.to/#/{uid})",
            &body[start..end]
        ));
        pos = end;
        if let Ok(u) = UserId::parse(uid.as_str())
            && !ids.contains(&u)
        {
            ids.push(u);
        }
    }
    md.push_str(&body[pos..]);

    let content = match FormattedBody::markdown(&md) {
        Some(html) => RoomMessageEventContent::text_html(body, html.body),
        None => RoomMessageEventContent::text_plain(body),
    }
    .add_mentions(Mentions::with_user_ids(ids));
    send_raw_retry(room, "m.room.message", serde_json::to_value(&content)?).await
}

/// Annuncia in chat un file già caricato nella cartella della stanza.
/// Per gli altri client Matrix resta un messaggio di testo leggibile.
pub async fn send_file(room: &Room, file: &ChatFile) -> anyhow::Result<()> {
    send_raw_retry(
        room,
        "m.room.message",
        json!({
            "msgtype": "m.text",
            "body": format!("📎 {} (cartella File → {})", file.name, file.path),
            CHAT_FILE_KEY: file,
            "m.mentions": {},
        }),
    )
    .await
}

pub async fn send_post(
    room: &Room,
    title: &str,
    body: &str,
    files: &[ChatFile],
) -> anyhow::Result<()> {
    send_raw_retry(
        room,
        BOARD_POST_EVENT_TYPE,
        json!({ "title": title, "body": body, "files": files }),
    )
    .await
}

pub async fn send_comment(room: &Room, post_id: &str, body: &str) -> anyhow::Result<()> {
    send_raw_retry(
        room,
        BOARD_COMMENT_EVENT_TYPE,
        json!({ "body": body, "m.relates_to": { "rel_type": "it.faxmachine.comment", "event_id": post_id } }),
    )
    .await
}

pub async fn members(room: &Room) -> anyhow::Result<Vec<MemberInfo>> {
    let mut out: Vec<MemberInfo> = room
        .members(RoomMemberships::JOIN | RoomMemberships::INVITE)
        .await
        .mx()?
        .into_iter()
        .map(|m| MemberInfo {
            user_id: m.user_id().to_string(),
            name: m
                .display_name()
                .unwrap_or(m.user_id().localpart())
                .to_string(),
            power: match m.power_level() {
                UserPowerLevel::Int(i) => i.into(),
                _ => i64::MAX, // creatore della stanza (room v12+)
            },
        })
        .collect();
    out.sort_by(|a, b| b.power.cmp(&a.power).then(a.name.cmp(&b.name)));
    Ok(out)
}

pub async fn invite(room: &Room, user_id: &str) -> anyhow::Result<()> {
    room.invite_user_by_id(&UserId::parse(user_id.trim())?)
        .await
        .mx()?;
    Ok(())
}

pub async fn kick(room: &Room, user_id: &str) -> anyhow::Result<()> {
    room.kick_user(&UserId::parse(user_id)?, None).await.mx()?;
    Ok(())
}

// ---------------- account ----------------

/// Sessione (dispositivo) dell'account.
#[derive(Clone, Debug, PartialEq)]
pub struct DeviceInfo {
    pub device_id: String,
    pub name: Option<String>,
    pub last_seen_ip: Option<String>,
    pub last_seen_ts: Option<u64>,
    /// È la sessione di questo client.
    pub current: bool,
}

/// Nome visualizzato dell'utente corrente.
pub async fn display_name(client: &Client) -> anyhow::Result<Option<String>> {
    client.account().get_display_name().await.mx()
}

pub async fn set_display_name(client: &Client, name: &str) -> anyhow::Result<()> {
    let name = name.trim();
    client
        .account()
        .set_display_name((!name.is_empty()).then_some(name))
        .await
        .mx()
}

/// Dati di autenticazione con password per le richieste UIA (User-Interactive Auth).
fn password_auth(client: &Client, password: &str, session: Option<String>) -> uiaa::AuthData {
    let user = client.user_id().map(|u| u.to_string()).unwrap_or_default();
    let mut p = uiaa::Password::new(
        uiaa::UserIdentifier::Matrix(uiaa::MatrixUserIdentifier::new(user)),
        password.to_string(),
    );
    p.session = session;
    uiaa::AuthData::Password(p)
}

/// Cambia la password. Il server chiude le altre sessioni; questa resta attiva.
pub async fn change_password(client: &Client, current: &str, new: &str) -> anyhow::Result<()> {
    let account = client.account();
    // La prima richiesta senza autenticazione serve solo a ottenere la sessione UIA.
    let session = match account.change_password(new, None).await {
        Ok(_) => return Ok(()),
        Err(e) => match e.as_uiaa_response() {
            Some(info) => info.session.clone(),
            None => return Err(anyhow::anyhow!("{e}")),
        },
    };
    match account
        .change_password(new, Some(password_auth(client, current, session)))
        .await
    {
        Ok(_) => Ok(()),
        Err(e) if e.as_uiaa_response().is_some() => anyhow::bail!("password attuale errata"),
        Err(e) => Err(anyhow::anyhow!("{e}")),
    }
}

/// Sessioni attive dell'account, la corrente per prima e poi dalla più recente.
pub async fn devices(client: &Client) -> anyhow::Result<Vec<DeviceInfo>> {
    let mine = client.device_id().map(|d| d.to_string());
    let mut out: Vec<DeviceInfo> = client
        .devices()
        .await
        .mx()?
        .devices
        .into_iter()
        .map(|d| DeviceInfo {
            current: Some(d.device_id.to_string()) == mine,
            device_id: d.device_id.to_string(),
            name: d.display_name,
            last_seen_ip: d.last_seen_ip,
            last_seen_ts: d.last_seen_ts.map(|t| u64::from(t.0)),
        })
        .collect();
    out.sort_by(|a, b| {
        b.current
            .cmp(&a.current)
            .then(b.last_seen_ts.cmp(&a.last_seen_ts))
    });
    Ok(out)
}

/// Chiude un'altra sessione dell'account (richiede la password).
pub async fn delete_device(client: &Client, device_id: &str, password: &str) -> anyhow::Result<()> {
    let ids = [OwnedDeviceId::from(device_id)];
    let session = match client.delete_devices(&ids, None).await {
        Ok(_) => return Ok(()),
        Err(e) => match e.as_uiaa_response() {
            Some(info) => info.session.clone(),
            None => return Err(anyhow::anyhow!("{e}")),
        },
    };
    match client
        .delete_devices(&ids, Some(password_auth(client, password, session)))
        .await
    {
        Ok(_) => Ok(()),
        Err(e) if e.as_uiaa_response().is_some() => anyhow::bail!("password errata"),
        Err(e) => Err(anyhow::anyhow!("{e}")),
    }
}
