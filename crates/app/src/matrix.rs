//! Integrazione con matrix-rust-sdk: login, sync, timeline e gestione stanze.
use futures::channel::mpsc::UnboundedSender;
use matrix_sdk::{
    Client, Room, RoomMemberships,
    config::SyncSettings,
    room::MessagesOptions,
    ruma::{
        OwnedUserId, UserId,
        api::client::{
            filter::RoomEventFilter,
            room::{
                Visibility, create_room::v3::Request as CreateRoomRequest,
                create_room::v3::RoomPreset,
            },
        },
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
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MediaKind {
    Image,
    Video,
    Audio,
}

impl ChatFile {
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
    Timeline(TimelineItem),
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

/// Registra gli handler e avvia il loop di sync (non ritorna finché il client è attivo).
pub async fn run_sync(client: Client, tx: UnboundedSender<AppEvent>) {
    let tx_ev = tx.clone();
    client.add_event_handler(move |ev: Raw<AnySyncTimelineEvent>, room: Room| {
        let tx = tx_ev.clone();
        async move {
            if let Some(item) = parse_event(room.room_id().as_str(), &ev) {
                let _ = tx.unbounded_send(AppEvent::Timeline(item));
            }
        }
    });

    let tx_sync = tx.clone();
    let res = client
        .sync_with_callback(SyncSettings::default(), move |_resp| {
            let tx = tx_sync.clone();
            async move {
                let _ = tx.unbounded_send(AppEvent::RoomsChanged);
                matrix_sdk::LoopCtrl::Continue
            }
        })
        .await;
    if let Err(e) = res {
        let _ = tx.unbounded_send(AppEvent::SyncError(e.to_string()));
    }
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
    let msgs = room.messages(opts).await.mx()?;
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
    room.send(content).await.mx()?;
    Ok(())
}

/// Annuncia in chat un file già caricato nella cartella della stanza.
/// Per gli altri client Matrix resta un messaggio di testo leggibile.
pub async fn send_file(room: &Room, file: &ChatFile) -> anyhow::Result<()> {
    room.send_raw(
        "m.room.message",
        json!({
            "msgtype": "m.text",
            "body": format!("📎 {} (cartella File → {})", file.name, file.path),
            CHAT_FILE_KEY: file,
            "m.mentions": {},
        }),
    )
    .await
    .mx()?;
    Ok(())
}

pub async fn send_post(
    room: &Room,
    title: &str,
    body: &str,
    files: &[ChatFile],
) -> anyhow::Result<()> {
    room.send_raw(
        BOARD_POST_EVENT_TYPE,
        json!({ "title": title, "body": body, "files": files }),
    )
    .await
    .mx()?;
    Ok(())
}

pub async fn send_comment(room: &Room, post_id: &str, body: &str) -> anyhow::Result<()> {
    room.send_raw(
        BOARD_COMMENT_EVENT_TYPE,
        json!({ "body": body, "m.relates_to": { "rel_type": "it.faxmachine.comment", "event_id": post_id } }),
    )
    .await.mx()?;
    Ok(())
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
