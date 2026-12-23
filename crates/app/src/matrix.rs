//! Integrazione con matrix-rust-sdk: login, sync, timeline e gestione stanze.
use std::{
    future::IntoFuture,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use futures::channel::mpsc::UnboundedSender;
use matrix_sdk::{
    Client, Room, RoomMemberships,
    config::SyncSettings,
    room::MessagesOptions,
    ruma::{
        OwnedDeviceId, OwnedUserId, TransactionId, UserId,
        api::client::{
            filter::{FilterDefinition, RoomEventFilter},
            room::{
                Visibility, create_room::v3::Request as CreateRoomRequest,
                create_room::v3::RoomPreset,
            },
            sync::sync_events::v3::Filter as SyncFilter,
            uiaa,
        },
        api::error::ErrorKind,
        events::{
            AnyMessageLikeEventContent, AnySyncTimelineEvent, Mentions,
            room::message::{FormattedBody, RoomMessageEventContent},
        },
        presence::PresenceState,
        serde::Raw,
    },
    send_queue::{LocalEcho, LocalEchoContent, RoomSendQueueUpdate},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use shared::BOARD_POST_EVENT_TYPE;

use crate::persist::{self, SavedSession};

/// Converte gli errori di matrix-sdk (non `Send` su wasm) in `anyhow::Error`.
pub trait Mx<T> {
    fn mx(self) -> anyhow::Result<T>;
}

impl<T, E: std::error::Error> Mx<T> for Result<T, E> {
    fn mx(self) -> anyhow::Result<T> {
        self.map_err(|e| anyhow::anyhow!("{}", error_chain(&e)))
    }
}

/// Messaggio dell'errore con tutte le cause: reqwest da solo dice «error sending request
/// for url …» e nasconde il motivo vero (DNS, TLS, connessione rifiutata) nelle `source`.
pub fn error_chain(e: &dyn std::error::Error) -> String {
    let mut msg = e.to_string();
    let mut src = e.source();
    while let Some(s) = src {
        let part = s.to_string();
        if !msg.contains(&part) {
            msg.push_str(": ");
            msg.push_str(&part);
        }
        src = s.source();
    }
    msg
}

pub const BOARD_COMMENT_EVENT_TYPE: &str = "it.faxmachine.board.comment";
/// Campo custom di `m.room.message` che descrive un file condiviso in chat.
pub const CHAT_FILE_KEY: &str = "it.faxmachine.file";
/// Cartella (nei file della stanza) dove finiscono i file condivisi in chat.
pub const CHAT_FOLDER: &str = "__chat";
/// Campo custom di `m.room.message` che descrive una GIF (KLIPY).
pub const CHAT_GIF_KEY: &str = "it.faxmachine.gif";
/// Tag di stanza (account data dell'utente) delle conversazioni archiviate. Le stanze
/// fissate in alto usano il tag standard `m.favourite`, così anche Element le vede.
pub const ARCHIVED_TAG: &str = "it.faxmachine.archived";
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

/// GIF inviata in chat: si mostra direttamente dal CDN del fornitore (KLIPY).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChatGif {
    pub url: String,
    #[serde(default)]
    pub w: u32,
    #[serde(default)]
    pub h: u32,
    #[serde(default)]
    pub title: String,
}

/// Le GIF si caricano da sole, quindi solo dal CDN di KLIPY: con un altro host chi manda il
/// messaggio vedrebbe l'IP di chi lo legge. Le altre restano un link nel testo.
fn is_gif_url(url: &str) -> bool {
    reqwest::Url::parse(url).is_ok_and(|u| {
        u.scheme() == "https"
            && u.host_str()
                .is_some_and(|h| h == "klipy.com" || h.ends_with(".klipy.com"))
    })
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

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ItemKind {
    Message {
        body: String,
        /// MXID menzionati (`m.mentions.user_ids`).
        mentions: Vec<String>,
        /// Menzione di tutta la stanza (`@room`, `m.mentions.room`).
        room_mention: bool,
        file: Option<ChatFile>,
        #[serde(default)]
        gif: Option<ChatGif>,
        /// Messaggio a cui risponde (`m.relates_to.m.in_reply_to`).
        #[serde(default)]
        reply_to: Option<String>,
    },
    /// Reazione (`m.reaction`, relazione `m.annotation`) a un messaggio.
    Reaction {
        target: String,
        key: String,
    },
    /// Cancellazione (`m.room.redaction`) di un evento: non si mostra, toglie il bersaglio.
    Redaction {
        redacts: String,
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
    /// Id dell'evento; per un'eco locale non ancora inviata è `~<transaction id>`.
    pub event_id: String,
    pub sender: String,
    pub ts: u64,
    pub kind: ItemKind,
    /// Transaction id dell'invio (solo per i propri eventi): lega l'eco locale
    /// all'evento vero che arriva con la sync.
    pub txn: Option<String>,
    pub delivery: Delivery,
}

/// Stato di consegna di un messaggio proprio inviato dalla coda (`SendQueue`).
#[derive(Clone, Debug, PartialEq, Default)]
pub enum Delivery {
    #[default]
    Sent,
    /// In coda o in invio: la coda riprova da sola quando torna la rete, anche dopo un
    /// riavvio dell'app (la coda sta nello store locale).
    Sending,
    /// Rifiutato dal server (`recoverable` = errore di rete, si riproverà).
    Failed { error: String, recoverable: bool },
}

/// Aggiornamento della coda di invio, tradotto per la UI.
#[derive(Clone, Debug)]
pub enum LocalUpdate {
    New(Box<TimelineItem>),
    Sent {
        room_id: String,
        txn: String,
        event_id: String,
    },
    Failed {
        room_id: String,
        txn: String,
        error: String,
        recoverable: bool,
    },
    Retrying {
        room_id: String,
        txn: String,
    },
    Cancelled {
        room_id: String,
        txn: String,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct RoomInfo {
    pub room_id: String,
    pub name: String,
    pub topic: Option<String>,
    pub invited: bool,
    /// Messaggio diretto: MXID dell'altra persona (il bot di servizio è escluso).
    pub dm: Option<String>,
    /// Fissata in cima alla barra laterale (tag `m.favourite`).
    pub pinned: bool,
    /// Archiviata: nascosta dagli elenchi principali (tag [`ARCHIVED_TAG`]).
    pub archived: bool,
    /// Canale di questa stanza (vedi `channels`): non compare da solo nella barra laterale.
    pub parent: Option<String>,
    /// Canali della stanza, oltre a «General» (la stanza stessa), testuali e vocali.
    pub children: Vec<String>,
    /// I canali vocali tra i `children` (la chiamata di «General» è quella della stanza).
    pub voice: Vec<String>,
    /// Livello di potere dell'utente corrente (`i64::MAX` per i creatori v12).
    pub power: i64,
    /// L'utente può creare ed eliminare canali.
    pub can_channels: bool,
    /// L'utente può pubblicare post in bacheca (gli ospiti no).
    pub can_post: bool,
    /// Ultimo post della bacheca letto (ms), dagli account data della stanza.
    pub board_read: Option<u64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MemberInfo {
    pub user_id: String,
    pub name: String,
    pub power: i64,
}

/// Avviso di chiamata MatrixRTC (MSC4075): lo invia chi avvia una chiamata, e i client
/// degli altri membri suonano o mostrano un avviso. È lo stesso evento di Element Call.
pub const RTC_NOTIFICATION_TYPE: &str = "org.matrix.msc4075.rtc.notification";
/// Forme precedenti dello stesso avviso, inviate dalle versioni più vecchie di Element.
const LEGACY_CALL_NOTIFY_TYPES: [&str; 2] = ["org.matrix.msc4075.call.notify", "m.call.notify"];
/// Durata predefinita dello squillo, in ms.
pub const RING_LIFETIME_MS: u64 = 30_000;

/// Chiamata avviata da un altro membro di una stanza.
#[derive(Clone, Debug, PartialEq)]
pub struct CallNotify {
    pub room_id: String,
    pub event_id: String,
    pub sender: String,
    /// Istante dell'avviso (ms, orologio del server).
    pub ts: u64,
    /// `true`: squilla (messaggi diretti); `false`: solo un avviso.
    pub ring: bool,
    /// Per quanto tempo l'avviso è valido, in ms.
    pub lifetime: u64,
    /// Invito personale: solo questi utenti vanno avvisati. Vuoto = tutta la stanza.
    pub targets: Vec<String>,
}

impl CallNotify {
    /// L'avviso è scaduto all'istante `now` (ms)?
    pub fn expired(&self, now: u64) -> bool {
        now > self.ts.saturating_add(self.lifetime)
    }
}

/// Riconosce un avviso di chiamata (forma attuale o vecchia).
fn parse_call_notify(room_id: &str, v: &Value) -> Option<CallNotify> {
    let ty = v["type"].as_str()?;
    let content = &v["content"];
    let ring = if ty == RTC_NOTIFICATION_TYPE {
        content["notification_type"].as_str()? == "ring"
    } else if LEGACY_CALL_NOTIFY_TYPES.contains(&ty) {
        content["notify_type"].as_str()? == "ring"
    } else {
        return None;
    };
    let origin = v["origin_server_ts"].as_u64().unwrap_or(0);
    let mentions = &content["m.mentions"];
    let targets = if mentions["room"].as_bool().unwrap_or(false) {
        Vec::new()
    } else {
        mentions["user_ids"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|u| u.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    };
    Some(CallNotify {
        targets,
        room_id: room_id.to_string(),
        event_id: v["event_id"].as_str()?.to_string(),
        sender: v["sender"].as_str()?.to_string(),
        ts: origin,
        ring,
        lifetime: content["lifetime"]
            .as_u64()
            .unwrap_or(RING_LIFETIME_MS)
            .min(120_000),
    })
}

/// Eventi che i task Matrix inviano alla UI.
pub enum AppEvent {
    RoomsChanged,
    /// Stato online/assente/offline di un utente (evento `m.presence`).
    Presence(Presence),
    /// La sync è tornata a rispondere (`true`) o non riesce a raggiungere il server.
    Online(bool),
    /// La sync ha saltato eventi della stanza: la cronologia in cache ha un buco.
    Gap(String),
    Timeline(Box<TimelineItem>),
    /// Un'altra sessione chiede di verificare questa (evento to-device).
    VerificationRequest {
        user_id: String,
        flow_id: String,
    },
    /// Eco locale o cambio di stato di un messaggio in coda di invio.
    Local(Box<LocalUpdate>),
    /// Un membro ha avviato una chiamata (anche eventi vecchi: la UI scarta i scaduti).
    CallNotify(CallNotify),
    /// Un utente ha cambiato profilo (nome o foto): l'avatar in cache va ricaricato.
    Profile(String),
    SyncError(String),
}

// ---------------- client ----------------

/// Stringa casuale di 32 cifre esadecimali (un UUID v4).
fn random_hex() -> String {
    matrix_sdk::ruma::TransactionId::new().to_string()
}

/// Numero casuale da 0 a `n` escluso. Le prime 12 cifre di un UUID v4 sono tutte casuali
/// (la tredicesima è la versione): su 48 bit lo squilibrio del resto è trascurabile.
pub fn random_below(n: u32) -> u32 {
    let r = u64::from_str_radix(&random_hex()[..12], 16).unwrap_or(0);
    (r % u64::from(n.max(1))) as u32
}

/// Percorso di un allegato nuovo in `folder` (`__chat`, `__posts`): un prefisso casuale di
/// 16 cifre davanti al nome, così due invii contemporanei non si sovrascrivono e il
/// percorso non si indovina. Il nome mostrato resta quello originale; il backend toglie il
/// prefisso dal nome del file scaricato.
///
/// Un file grande che non arriva in fondo si riprende solo sullo stesso percorso: finché
/// l'upload non riesce ([`attachment_done`]), lo stesso file nella stessa stanza lo riusa.
pub fn attachment_path(room_id: &str, folder: &str, name: &str, bytes: &[u8]) -> String {
    let new = || format!("{folder}/{}-{name}", &random_hex()[..16]);
    if bytes.len() <= crate::api::MULTIPART_THRESHOLD {
        return new();
    }
    let key = format!("{room_id}/{folder}/{name}/{}", crate::api::md5_hex(bytes));
    match PENDING_UPLOADS.lock() {
        Ok(mut m) => m.entry(key).or_insert_with(new).clone(),
        Err(_) => new(),
    }
}

/// L'allegato è stato caricato: un nuovo invio dello stesso file avrà un percorso nuovo.
pub fn attachment_done(path: &str) {
    if let Ok(mut m) = PENDING_UPLOADS.lock() {
        m.retain(|_, p| p != path);
    }
}

/// Percorsi degli allegati grandi non ancora caricati del tutto.
static PENDING_UPLOADS: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<String, String>>,
> = std::sync::LazyLock::new(Default::default);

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

async fn build_client(
    homeserver: &str,
    store_id: &str,
    store_key: Option<&str>,
) -> anyhow::Result<Client> {
    let builder = Client::builder().homeserver_url(homeserver);
    #[cfg(not(target_arch = "wasm32"))]
    let builder = {
        use sha2::{Digest, Sha256};
        // La chiave è già casuale: basta portarla a 32 byte, senza la derivazione lenta che
        // serve per le password.
        let key: Option<[u8; 32]> = store_key.map(|k| Sha256::digest(k.as_bytes()).into());
        let config =
            matrix_sdk::SqliteStoreConfig::new(persist::data_dir().join("store").join(store_id))
                .key(key.as_ref().map(|k| k.as_slice()));
        builder.sqlite_store_with_config_and_cache_path(config, None::<std::path::PathBuf>)
    };
    // Sul web la chiave starebbe nel `localStorage`, accanto ai dati che dovrebbe proteggere.
    #[cfg(target_arch = "wasm32")]
    let _ = store_key;
    // Android: CA di sistema lette dai file, senza il verificatore di piattaforma (vedi tls.rs).
    #[cfg(target_os = "android")]
    let builder = builder
        .disable_built_in_root_certificates()
        .add_root_certificates(crate::tls::roots());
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
    let store_key =
        (!cfg!(target_arch = "wasm32")).then(|| format!("{}{}", random_hex(), random_hex()));
    let client = build_client(homeserver, &store_id, store_key.as_deref()).await?;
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
        store_key,
        session,
    };
    persist::save(&saved);
    Ok((client, saved))
}

pub async fn restore(saved: &SavedSession) -> anyhow::Result<Client> {
    let client = build_client(
        &saved.homeserver,
        &saved.store_id,
        saved.store_key.as_deref(),
    )
    .await?;
    client.restore_session(saved.session.clone()).await.mx()?;
    Ok(client)
}

pub async fn logout(client: &Client) {
    let _ = client.matrix_auth().logout().await;
    persist::clear();
    // Messaggi e chiavi non restano sul dispositivo di chi è uscito.
    persist::sweep_stores(None).await;
}

// ---------------- sync ----------------

fn parse_event(room_id: &str, raw: &Raw<AnySyncTimelineEvent>) -> Option<TimelineItem> {
    let v: Value = raw.deserialize_as().ok()?;
    let ty = v["type"].as_str()?;
    let content = &v["content"];
    let kind = match ty {
        "m.room.message" => {
            let reply_to = reply_target(content);
            let body = content["body"].as_str()?;
            ItemKind::Message {
                body: if reply_to.is_some() {
                    strip_reply_fallback(body)
                } else {
                    body
                }
                .to_string(),
                mentions: content["m.mentions"]["user_ids"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|u| u.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default(),
                room_mention: content["m.mentions"]["room"].as_bool().unwrap_or(false),
                file: serde_json::from_value(content[CHAT_FILE_KEY].clone()).ok(),
                gif: serde_json::from_value::<ChatGif>(content[CHAT_GIF_KEY].clone())
                    .ok()
                    .filter(|g| is_gif_url(&g.url)),
                reply_to,
            }
        }
        "m.reaction" => {
            let rel = &content["m.relates_to"];
            if rel["rel_type"].as_str()? != "m.annotation" {
                return None;
            }
            ItemKind::Reaction {
                target: rel["event_id"].as_str()?.to_string(),
                key: rel["key"].as_str()?.to_string(),
            }
        }
        // Dalla v11 delle stanze `redacts` sta nel contenuto, prima era al livello dell'evento.
        "m.room.redaction" => ItemKind::Redaction {
            redacts: content["redacts"]
                .as_str()
                .or_else(|| v["redacts"].as_str())?
                .to_string(),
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
        txn: v["unsigned"]["transaction_id"].as_str().map(str::to_string),
        delivery: Delivery::Sent,
    })
}

/// Evento a cui risponde un messaggio. Nei thread `m.in_reply_to` con
/// `is_falling_back` è solo un ripiego per i client senza thread: non è una risposta.
fn reply_target(content: &Value) -> Option<String> {
    let rel = &content["m.relates_to"];
    if rel["rel_type"] == "m.thread" && rel["is_falling_back"].as_bool().unwrap_or(false) {
        return None;
    }
    rel["m.in_reply_to"]["event_id"]
        .as_str()
        .map(str::to_string)
}

/// Toglie dal corpo la citazione che i client vecchi mettono in cima alle risposte
/// (righe `> …` seguite da una riga vuota).
fn strip_reply_fallback(body: &str) -> &str {
    if !body.starts_with("> ") {
        return body;
    }
    let mut rest = body;
    while let Some(line_end) = rest.find('\n') {
        if !rest.starts_with('>') {
            break;
        }
        rest = &rest[line_end + 1..];
    }
    if rest.starts_with('>') {
        return body; // tutto citazione: meglio non toccarlo
    }
    rest.strip_prefix('\n').unwrap_or(rest)
}

/// Eco locale di un evento in coda: lo stesso parsing degli eventi veri, su un evento
/// costruito con il contenuto in coda.
fn parse_local(room_id: &str, me: &str, echo: &LocalEcho) -> Option<TimelineItem> {
    let LocalEchoContent::Event {
        serialized_event,
        send_handle,
        send_error,
    } = &echo.content
    else {
        return None;
    };
    let (raw, ty) = serialized_event.raw();
    let txn = echo.transaction_id.to_string();
    let ev = json!({
        "type": ty,
        "content": raw.deserialize_as::<Value>().ok()?,
        "event_id": format!("~{txn}"),
        "sender": me,
        "origin_server_ts": u64::from(send_handle.created_at.get()),
    });
    let raw = Raw::from_json(serde_json::value::to_raw_value(&ev).ok()?);
    let mut item = parse_event(room_id, &raw)?;
    item.txn = Some(txn);
    item.delivery = match send_error {
        Some(e) => Delivery::Failed {
            error: e.to_string(),
            recoverable: false,
        },
        None => Delivery::Sending,
    };
    Some(item)
}

/// Accende la coda di invio e ne inoltra gli aggiornamenti alla UI: prima le eco dei
/// messaggi rimasti in coda (anche da una sessione precedente), poi i cambi di stato.
pub async fn run_send_queue(client: Client, tx: UnboundedSender<AppEvent>) {
    let queue = client.send_queue();
    let mut updates = queue.subscribe();
    queue.set_enabled(true).await;
    let me = client.user_id().map(|u| u.to_string()).unwrap_or_default();
    if let Ok(all) = queue.local_echoes().await {
        for (room_id, echoes) in all {
            for echo in &echoes {
                if let Some(item) = parse_local(room_id.as_str(), &me, echo) {
                    let _ = tx.unbounded_send(AppEvent::Local(Box::new(LocalUpdate::New(
                        Box::new(item),
                    ))));
                }
            }
        }
    }
    loop {
        let up = match updates.recv().await {
            Ok(u) => u,
            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
            Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
        };
        let room_id = up.room_id.to_string();
        let local = match up.update {
            RoomSendQueueUpdate::NewLocalEvent(echo) => {
                parse_local(&room_id, &me, &echo).map(|i| LocalUpdate::New(Box::new(i)))
            }
            RoomSendQueueUpdate::SentEvent {
                transaction_id,
                event_id,
            } => Some(LocalUpdate::Sent {
                room_id,
                txn: transaction_id.to_string(),
                event_id: event_id.to_string(),
            }),
            RoomSendQueueUpdate::SendError {
                transaction_id,
                error,
                is_recoverable,
            } => {
                if is_recoverable {
                    // Errore di rete: la coda della stanza si ferma. Si riaccende dopo
                    // una pausa (e comunque quando la sync torna online).
                    let c = client.clone();
                    let rid = up.room_id.clone();
                    matrix_sdk::executor::spawn(async move {
                        matrix_sdk::sleep::sleep(SEND_RETRY_PAUSE).await;
                        if let Some(room) = c.get_room(&rid) {
                            room.send_queue().set_enabled(true);
                        }
                    });
                }
                Some(LocalUpdate::Failed {
                    room_id,
                    txn: transaction_id.to_string(),
                    error: error.to_string(),
                    recoverable: is_recoverable,
                })
            }
            RoomSendQueueUpdate::RetryEvent { transaction_id } => Some(LocalUpdate::Retrying {
                room_id,
                txn: transaction_id.to_string(),
            }),
            RoomSendQueueUpdate::CancelledLocalEvent { transaction_id } => {
                Some(LocalUpdate::Cancelled {
                    room_id,
                    txn: transaction_id.to_string(),
                })
            }
            _ => None,
        };
        if let Some(l) = local {
            let _ = tx.unbounded_send(AppEvent::Local(Box::new(l)));
        }
    }
}

/// Pausa prima di riaccendere la coda di una stanza dopo un errore di rete.
const SEND_RETRY_PAUSE: Duration = Duration::from_secs(5);

/// Eco locale con quel transaction id, per riprovare o annullare l'invio.
async fn local_echo(room: &Room, txn: &str) -> anyhow::Result<LocalEcho> {
    let (echoes, _) = room.send_queue().subscribe().await.mx()?;
    echoes
        .into_iter()
        .find(|e| e.transaction_id.as_str() == txn)
        .ok_or_else(|| anyhow::anyhow!("il messaggio non è più in coda"))
}

/// Riprova un invio fallito.
pub async fn retry_local(room: &Room, txn: &str) -> anyhow::Result<()> {
    room.send_queue().set_enabled(true);
    if let LocalEchoContent::Event {
        send_handle,
        send_error: Some(_),
        ..
    } = local_echo(room, txn).await?.content
    {
        send_handle.unwedge().await.mx()?;
    }
    Ok(())
}

/// Toglie dalla coda un messaggio non ancora inviato.
pub async fn cancel_local(room: &Room, txn: &str) -> anyhow::Result<()> {
    if let LocalEchoContent::Event { send_handle, .. } = local_echo(room, txn).await?.content {
        send_handle.abort().await.mx()?;
    }
    Ok(())
}

/// Mette in coda un messaggio: l'eco locale compare subito, l'invio avviene in
/// background e sopravvive a cadute di rete e riavvii.
async fn enqueue(room: &Room, ty: &str, content: &Value) -> anyhow::Result<()> {
    let raw: Raw<AnyMessageLikeEventContent> =
        Raw::from_json(serde_json::value::to_raw_value(content)?);
    room.send_queue().send_raw(raw, ty.to_string()).await.mx()?;
    Ok(())
}

/// Attesa massima di una sync long-poll lato server.
const SYNC_TIMEOUT: Duration = Duration::from_secs(30);
/// Margine oltre il long-poll: oltre questo la richiesta è considerata appesa (su wasm
/// matrix-sdk non applica timeout, e una connessione mobile morta non chiude mai il fetch).
const SYNC_GRACE: Duration = Duration::from_secs(25);
/// Nessun input dall'utente da qualche minuto: la presenza diventa «assente». Lo scrive la
/// UI (che vede tastiera e mouse), lo legge la sync.
pub static IDLE: AtomicBool = AtomicBool::new(false);

/// Stato di presenza di un utente.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PresenceKind {
    Online,
    Idle,
    #[default]
    Offline,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Presence {
    pub user_id: String,
    pub kind: PresenceKind,
    /// Ultima attività nota (ms dall'epoca), per «visto 5 min fa».
    pub last_active: Option<u64>,
    /// Stato scritto dall'utente.
    pub status: Option<String>,
}

impl Presence {
    fn from_event(ev: &matrix_sdk::ruma::events::presence::PresenceEvent) -> Self {
        let c = &ev.content;
        Self::build(
            ev.sender.to_string(),
            &c.presence,
            c.currently_active,
            c.last_active_ago.map(u64::from),
            c.status_msg.clone(),
        )
    }

    fn build(
        user_id: String,
        state: &PresenceState,
        currently_active: Option<bool>,
        last_active_ago: Option<u64>,
        status: Option<String>,
    ) -> Self {
        let kind = match state {
            PresenceState::Online if currently_active == Some(false) => PresenceKind::Idle,
            PresenceState::Online => PresenceKind::Online,
            PresenceState::Unavailable => PresenceKind::Idle,
            _ => PresenceKind::Offline,
        };
        Self {
            user_id,
            kind,
            last_active: last_active_ago.map(|ago| crate::net::now_ms().saturating_sub(ago)),
            status: status.filter(|s| !s.trim().is_empty()),
        }
    }
}

/// Presenza di un utente chiesta al server (profilo aperto prima che la sync la porti).
pub async fn presence_of(client: &Client, user_id: &str) -> anyhow::Result<Presence> {
    use matrix_sdk::ruma::api::client::presence::get_presence;
    let uid = UserId::parse(user_id)?;
    let res = client
        .send(get_presence::v3::Request::new(uid))
        .await
        .mx()?;
    Ok(Presence::build(
        user_id.to_string(),
        &res.presence,
        res.currently_active,
        res.last_active_ago.map(|d| d.as_millis() as u64),
        res.status_msg,
    ))
}

/// Campo personalizzato del profilo con la descrizione (markdown), letto da tutti.
pub const BIO_FIELD: &str = "it.faxmachine.bio";
/// Lunghezza massima della descrizione.
pub const BIO_MAX: usize = 1000;

/// Profilo pubblico di un utente (profili estesi, Matrix 1.16).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct UserProfile {
    pub name: Option<String>,
    pub bio: Option<String>,
    /// Fuso orario IANA dichiarato (`m.tz`), per mostrare l'ora locale della persona.
    pub tz: Option<String>,
}

pub async fn user_profile(client: &Client, user_id: &str) -> anyhow::Result<UserProfile> {
    let uid = UserId::parse(user_id)?;
    let res = client.account().fetch_user_profile_of(&uid).await.mx()?;
    let text = |k: &str| {
        res.data
            .get(k)
            .and_then(Value::as_str)
            .map(str::to_string)
            .filter(|s| !s.trim().is_empty())
    };
    Ok(UserProfile {
        name: text("displayname"),
        bio: text(BIO_FIELD),
        tz: text("m.tz"),
    })
}

/// Imposta (o toglie, se vuota) la descrizione del proprio profilo.
pub async fn set_bio(client: &Client, bio: &str) -> anyhow::Result<()> {
    use matrix_sdk::ruma::profile::ProfileFieldValue;
    let bio = bio.trim();
    anyhow::ensure!(
        bio.chars().count() <= BIO_MAX,
        "la descrizione supera i {BIO_MAX} caratteri"
    );
    let account = client.account();
    if bio.is_empty() {
        account.delete_profile_field(BIO_FIELD.into()).await.mx()?;
    } else {
        account
            .set_profile_field(ProfileFieldValue::new(BIO_FIELD, json!(bio))?)
            .await
            .mx()?;
    }
    Ok(())
}

/// Una pagina di risultati della ricerca dei messaggi.
pub struct SearchPage {
    pub items: Vec<TimelineItem>,
    pub count: Option<u64>,
    pub next: Option<String>,
}

/// Ricerca full-text dei messaggi sul server (`/search`), dai più recenti. Con `room`
/// solo in quella stanza. Le stanze cifrate il server non le può cercare.
pub async fn search_messages(
    client: &Client,
    term: &str,
    room: Option<&str>,
    next: Option<String>,
) -> anyhow::Result<SearchPage> {
    use matrix_sdk::ruma::{
        OwnedRoomId, UInt,
        api::client::search::search_events::v3::{Categories, Criteria, OrderBy, Request},
    };
    let mut criteria = Criteria::new(term.trim().to_string());
    criteria.order_by = Some(OrderBy::Recent);
    criteria.event_context.before_limit = UInt::MIN;
    criteria.event_context.after_limit = UInt::MIN;
    criteria.filter.types = Some(vec!["m.room.message".into()]);
    criteria.filter.limit = Some(UInt::from(30u32));
    if let Some(r) = room {
        criteria.filter.rooms = Some(vec![OwnedRoomId::try_from(r)?]);
    }
    let mut cats = Categories::new();
    cats.room_events = Some(criteria);
    let mut req = Request::new(cats);
    req.next_batch = next;
    let res = client.send(req).await.mx()?;
    let ev = res.search_categories.room_events;
    let items = ev
        .results
        .into_iter()
        .filter_map(|r| {
            let raw = r.result?;
            let v: Value = raw.deserialize_as().ok()?;
            let rid = v["room_id"].as_str()?.to_string();
            parse_event(&rid, &raw.cast())
        })
        .filter(|i| matches!(i.kind, ItemKind::Message { .. }))
        .collect();
    Ok(SearchPage {
        items,
        count: ev.count.map(u64::from),
        next: ev.next_batch,
    })
}

/// Pubblica il fuso orario del dispositivo (`m.tz`) se è cambiato: gli altri vedono la
/// tua ora locale nel profilo.
pub async fn sync_timezone(client: &Client, tz: &str) -> anyhow::Result<()> {
    use matrix_sdk::ruma::profile::ProfileFieldValue;
    let Some(me) = client.user_id().map(|u| u.to_string()) else {
        return Ok(());
    };
    if tz.is_empty() || user_profile(client, &me).await?.tz.as_deref() == Some(tz) {
        return Ok(());
    }
    client
        .account()
        .set_profile_field(ProfileFieldValue::new("m.tz", json!(tz))?)
        .await
        .mx()?;
    Ok(())
}

/// Segna come letta la stanza fino all'ultimo messaggio (ricevuta di lettura privata e
/// marcatore `m.fully_read`), così vale anche sugli altri dispositivi.
pub async fn mark_read(room: &Room) -> anyhow::Result<()> {
    use matrix_sdk::ruma::{
        api::client::receipt::create_receipt::v3::ReceiptType, events::receipt::ReceiptThread,
    };
    let mut opts = MessagesOptions::backward();
    opts.limit = 1u32.into();
    let page = room.messages(opts).await.mx()?;
    let Some(event_id) = page
        .chunk
        .first()
        .and_then(|e| e.event_id())
        .map(|e| e.to_owned())
    else {
        return Ok(());
    };
    room.send_single_receipt(
        ReceiptType::FullyRead,
        ReceiptThread::Unthreaded,
        event_id.clone(),
    )
    .await
    .mx()?;
    room.send_single_receipt(
        ReceiptType::ReadPrivate,
        ReceiptThread::Unthreaded,
        event_id,
    )
    .await
    .mx()?;
    Ok(())
}

/// Attesa massima tra due tentativi quando la rete non risponde.
const MAX_BACKOFF: Duration = Duration::from_secs(20);

/// Filtro di sync: presenza sì (pallino online accanto agli utenti), niente eventi
/// effimeri (digitazione, ricevute di lettura), che l'app non mostra ma che
/// sveglierebbero la sync a ogni cambiamento.
fn sync_filter() -> FilterDefinition {
    let mut f = FilterDefinition::default();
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
    let tx_ver = tx.clone();
    client.add_event_handler(
        move |ev: matrix_sdk::ruma::events::key::verification::request::ToDeviceKeyVerificationRequestEvent| {
            let tx = tx_ver.clone();
            async move {
                let _ = tx.unbounded_send(AppEvent::VerificationRequest {
                    user_id: ev.sender.to_string(),
                    flow_id: ev.content.transaction_id.to_string(),
                });
            }
        },
    );
    let tx_pr = tx.clone();
    client.add_event_handler(
        move |ev: matrix_sdk::ruma::events::presence::PresenceEvent| {
            let tx = tx_pr.clone();
            async move {
                let _ = tx.unbounded_send(AppEvent::Presence(Presence::from_event(&ev)));
            }
        },
    );
    let tx_ev = tx.clone();
    client.add_event_handler(move |ev: Raw<AnySyncTimelineEvent>, room: Room| {
        let tx = tx_ev.clone();
        async move {
            let rid = room.room_id().as_str();
            if let Some(item) = parse_event(rid, &ev) {
                let _ = tx.unbounded_send(AppEvent::Timeline(Box::new(item)));
            } else if let Ok(v) = ev.deserialize_as::<Value>() {
                if let Some(n) = parse_call_notify(rid, &v) {
                    let _ = tx.unbounded_send(AppEvent::CallNotify(n));
                } else if v["type"] == "m.room.member"
                    && v["content"]["membership"] == "join"
                    && let Some(uid) = v["state_key"].as_str()
                {
                    let _ = tx.unbounded_send(AppEvent::Profile(uid.to_string()));
                }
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
                .get_or_upload_filter("fax-machine-sync-v2", sync_filter())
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
        // La sync stessa dice al server se si è attivi o assenti (nessun input da un po').
        let state = if IDLE.load(Ordering::Relaxed) {
            PresenceState::Unavailable
        } else {
            PresenceState::Online
        };
        let mut settings = SyncSettings::default()
            .timeout(SYNC_TIMEOUT)
            .set_presence(state);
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
        let tags = room.tags().await.ok().flatten().unwrap_or_default();
        let archived = tags.keys().any(|t| t.as_ref() == ARCHIVED_TAG);
        let name = match dm_name {
            Some(n) => n,
            None => room
                .display_name()
                .await
                .map(|n| n.to_string())
                .unwrap_or_else(|_| room.room_id().to_string()),
        };
        let meta = crate::channels::room_meta(&room).await;
        out.push(RoomInfo {
            room_id: room.room_id().to_string(),
            name,
            topic: room.topic(),
            invited,
            dm,
            pinned: room.is_favourite(),
            archived,
            parent: meta.parent,
            children: meta.children,
            voice: meta.voice,
            power: meta.power,
            can_channels: meta.can_channels,
            can_post: meta.can_post,
            board_read: meta.board_read,
        });
    }
    out.sort_by(|a, b| {
        b.invited
            .cmp(&a.invited)
            .then(a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    out
}

/// Fissa in alto (`m.favourite`) o archivia una stanza: è un tag dell'utente, quindi vale
/// su tutti i suoi dispositivi.
pub async fn set_room_flag(
    room: &Room,
    pinned: Option<bool>,
    archived: Option<bool>,
) -> anyhow::Result<()> {
    use matrix_sdk::ruma::events::tag::{TagInfo, TagName};
    if let Some(p) = pinned {
        room.set_is_favourite(p, None).await.mx()?;
    }
    if let Some(a) = archived {
        let tag = TagName::from(ARCHIVED_TAG);
        if a {
            room.set_tag(tag, TagInfo::new()).await.mx()?;
        } else {
            room.remove_tag(tag).await.mx()?;
        }
    }
    Ok(())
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

/// Una pagina di cronologia, dalla più recente: gli elementi in ordine cronologico e il
/// token per andare ancora indietro (`None` se si è arrivati all'inizio della stanza).
pub struct HistoryPage {
    pub items: Vec<TimelineItem>,
    pub older: Option<String>,
}

/// Carica la cronologia filtrata per tipo di evento (chat o bacheca): le pagine più
/// recenti se `from` è `None`, altrimenti quelle prima del token.
pub async fn load_history(
    room: &Room,
    types: &[&str],
    limit: u32,
    from: Option<String>,
) -> anyhow::Result<HistoryPage> {
    let mut filter = RoomEventFilter::default();
    filter.types = Some(types.iter().map(|s| s.to_string()).collect());
    let mut opts = MessagesOptions::backward();
    opts.filter = filter;
    opts.limit = limit.into();
    opts.from = from;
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
    // Senza `end` (o con una pagina vuota) non c'è altro prima.
    let older = msgs.end.filter(|_| !msgs.chunk.is_empty());
    Ok(HistoryPage { items, older })
}

// ---------------- cache della cronologia ----------------

/// Versione del formato in cache: cambiandola, le cache vecchie si ignorano.
const HISTORY_CACHE_VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
struct CachedItem {
    event_id: String,
    sender: String,
    ts: u64,
    kind: ItemKind,
}

#[derive(Serialize, Deserialize)]
struct CachedPage {
    v: u32,
    items: Vec<CachedItem>,
    older: Option<String>,
}

fn history_key(room: &Room, tag: &str) -> Vec<u8> {
    format!("fax-history:{}:{tag}", room.room_id()).into_bytes()
}

/// Le stanze cifrate (o non ancora note) non si mettono in cache: il loro testo in
/// chiaro non deve finire sul disco.
fn cacheable(room: &Room) -> bool {
    let state = room.encryption_state();
    !state.is_encrypted() && !state.is_unknown()
}

/// La stanza è sicuramente non cifrata: se lo stato non è noto lo si chiede al server, e nel
/// dubbio la risposta è no.
pub async fn surely_unencrypted(room: &Room) -> bool {
    room.latest_encryption_state()
        .await
        .is_ok_and(|s| !s.is_encrypted() && !s.is_unknown())
}

/// Cosa può fare l'utente corrente nella stanza. Il server ricontrolla comunque: qui serve
/// solo a non mostrare azioni che fallirebbero.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rights {
    pub power: i64,
    pub invite: bool,
}

pub async fn my_rights(room: &Room) -> Rights {
    let me = room.own_user_id();
    let Ok(pl) = room.power_levels().await else {
        return Rights::default();
    };
    let power = crate::channels::power_value(pl.for_user(me));
    Rights {
        power,
        invite: power >= shared::MEMBER_POWER && pl.user_can_invite(me),
    }
}

/// Salva nello store locale (sqlite o IndexedDB) l'ultima pagina di cronologia, per
/// mostrarla subito al prossimo avvio anche senza rete.
pub async fn cache_history(room: &Room, tag: &str, page: &HistoryPage) {
    if !cacheable(room) {
        return;
    }
    let cached = CachedPage {
        v: HISTORY_CACHE_VERSION,
        items: page
            .items
            .iter()
            .map(|i| CachedItem {
                event_id: i.event_id.clone(),
                sender: i.sender.clone(),
                ts: i.ts,
                kind: i.kind.clone(),
            })
            .collect(),
        older: page.older.clone(),
    };
    let Ok(bytes) = serde_json::to_vec(&cached) else {
        return;
    };
    if let Err(e) = room
        .client()
        .state_store()
        .set_custom_value_no_read(&history_key(room, tag), bytes)
        .await
    {
        tracing::warn!("cronologia non salvata in cache: {e}");
    }
}

/// Ultima pagina di cronologia salvata con [`cache_history`].
pub async fn cached_history(room: &Room, tag: &str) -> Option<HistoryPage> {
    if !cacheable(room) {
        return None;
    }
    let bytes = room
        .client()
        .state_store()
        .get_custom_value(&history_key(room, tag))
        .await
        .ok()??;
    let cached: CachedPage = serde_json::from_slice(&bytes).ok()?;
    if cached.v != HISTORY_CACHE_VERSION {
        return None;
    }
    let rid = room.room_id().to_string();
    Some(HistoryPage {
        items: cached
            .items
            .into_iter()
            .map(|c| TimelineItem {
                room_id: rid.clone(),
                event_id: c.event_id,
                sender: c.sender,
                ts: c.ts,
                kind: c.kind,
                txn: None,
                delivery: Delivery::Sent,
            })
            .collect(),
        older: cached.older,
    })
}

/// Localpart riservato alla menzione di tutta la stanza.
pub const ROOM_MENTION: &str = "room";

/// L'utente corrente può menzionare tutta la stanza (`@room`)? Lo decide il livello
/// `notifications.room` dei permessi della stanza (di norma 50, moderatori).
pub async fn can_mention_room(room: &Room) -> bool {
    match room.power_levels().await {
        Ok(pl) => pl.user_can_trigger_room_notification(room.own_user_id()),
        Err(_) => false,
    }
}

/// Invia un messaggio markdown. Le occorrenze `@localpart` di membri della stanza
/// diventano menzioni (`m.mentions`) e, nel corpo HTML, link `matrix.to` (pill).
/// `@room` menziona tutta la stanza, solo se `room_allowed` (vedi [`can_mention_room`]).
/// Con `reply` = (evento, mittente) il messaggio è una risposta e il mittente
/// dell'originale viene menzionato, così riceve l'avviso.
pub async fn send_text(
    room: &Room,
    body: &str,
    members: &[MemberInfo],
    room_allowed: bool,
    reply: Option<(&str, &str)>,
) -> anyhow::Result<()> {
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

    let mut mentions = Mentions::with_user_ids(ids);
    mentions.room = room_allowed
        && members
            .iter()
            .all(|m| crate::ui::short_name(&m.user_id) != ROOM_MENTION)
        && !crate::markdown::find_mentions(body, &[ROOM_MENTION]).is_empty();
    let content = match FormattedBody::markdown(&md) {
        Some(html) => RoomMessageEventContent::text_html(body, html.body),
        None => RoomMessageEventContent::text_plain(body),
    }
    .add_mentions(mentions);
    let mut content = serde_json::to_value(&content)?;
    if let Some((event_id, sender)) = reply {
        add_reply(&mut content, event_id, sender, room.own_user_id().as_str());
    }
    enqueue(room, "m.room.message", &content).await
}

/// Trasforma il contenuto in una risposta (relazione `m.in_reply_to`, senza la vecchia
/// citazione di ripiego, non più richiesta dalla specifica) e menziona l'autore.
fn add_reply(content: &mut Value, event_id: &str, sender: &str, me: &str) {
    content["m.relates_to"] = json!({ "m.in_reply_to": { "event_id": event_id } });
    if sender == me {
        return;
    }
    if !content["m.mentions"].is_object() {
        content["m.mentions"] = json!({});
    }
    let ids = &mut content["m.mentions"]["user_ids"];
    if !ids.is_array() {
        *ids = json!([]);
    }
    if let Some(a) = ids.as_array_mut()
        && !a.iter().any(|u| u == sender)
    {
        a.push(json!(sender));
    }
}

/// Annuncia in chat un file già caricato nella cartella della stanza.
/// Per gli altri client Matrix resta un messaggio di testo leggibile.
pub async fn send_file(room: &Room, file: &ChatFile) -> anyhow::Result<()> {
    enqueue(
        room,
        "m.room.message",
        &json!({
            "msgtype": "m.text",
            "body": format!("📎 {} (cartella File → {})", file.name, file.path),
            CHAT_FILE_KEY: file,
            "m.mentions": {},
        }),
    )
    .await
}

/// Invia una GIF. Per gli altri client Matrix è un messaggio con il link.
pub async fn send_gif(room: &Room, gif: &ChatGif) -> anyhow::Result<()> {
    enqueue(
        room,
        "m.room.message",
        &json!({
            "msgtype": "m.text",
            "body": gif.url,
            CHAT_GIF_KEY: gif,
            "m.mentions": {},
        }),
    )
    .await
}

/// Aggiunge una reazione (emoji) a un messaggio.
pub async fn send_reaction(room: &Room, event_id: &str, key: &str) -> anyhow::Result<()> {
    enqueue(
        room,
        "m.reaction",
        &json!({
            "m.relates_to": { "rel_type": "m.annotation", "event_id": event_id, "key": key },
        }),
    )
    .await
}

/// Cancella un proprio evento (es. per togliere una reazione). Un'eco locale non ancora
/// inviata si toglie dalla coda.
pub async fn redact(room: &Room, event_id: &str, txn: Option<&str>) -> anyhow::Result<()> {
    if let Some(local) = event_id.strip_prefix('~') {
        return cancel_local(room, txn.unwrap_or(local)).await;
    }
    let id = matrix_sdk::ruma::EventId::parse(event_id)?;
    room.redact(&id, None, None).await.mx()?;
    Ok(())
}

/// Avvisa i membri della stanza che è iniziata una chiamata (MSC4075). Nei messaggi
/// diretti il telefono squilla (`ring`), nelle stanze compare solo un avviso.
pub async fn send_call_notify(room: &Room, ring: bool) -> anyhow::Result<()> {
    let now = js_now_ms();
    send_raw_retry(
        room,
        RTC_NOTIFICATION_TYPE,
        json!({
            "notification_type": if ring { "ring" } else { "notification" },
            "sender_ts": now,
            "lifetime": RING_LIFETIME_MS,
            "m.mentions": { "user_ids": [], "room": true },
        }),
    )
    .await
}

/// Invita una persona nella chiamata in corso: squilla solo a lei (`m.mentions`).
pub async fn send_call_invite(room: &Room, user_id: &str) -> anyhow::Result<()> {
    send_raw_retry(
        room,
        RTC_NOTIFICATION_TYPE,
        json!({
            "notification_type": "ring",
            "sender_ts": js_now_ms(),
            "lifetime": RING_LIFETIME_MS,
            "m.mentions": { "user_ids": [user_id], "room": false },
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
            // I creatori delle stanze v12+ valgono `i64::MAX`.
            power: crate::channels::power_value(m.power_level()),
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
    /// Verificata (con la firma incrociata o a mano); `None` se le chiavi non sono note.
    pub verified: Option<bool>,
}

/// Stato della cifratura dell'account, per le Impostazioni.
#[derive(Clone, Debug, PartialEq)]
pub struct SecurityStatus {
    /// L'account ha un'identità di firma incrociata sul server.
    pub cross_signing: bool,
    /// Questa sessione ha le chiavi private di firma (può verificare le altre).
    pub can_sign: bool,
    /// Questa sessione è verificata.
    pub this_verified: bool,
}

pub async fn security_status(client: &Client) -> anyhow::Result<SecurityStatus> {
    let enc = client.encryption();
    let user = client
        .user_id()
        .ok_or_else(|| anyhow::anyhow!("sessione assente"))?;
    let cross_signing = enc.get_user_identity(user).await.mx()?.is_some();
    let can_sign = enc
        .cross_signing_status()
        .await
        .is_some_and(|s| s.is_complete());
    let this_verified = enc
        .get_own_device()
        .await
        .mx()?
        .is_some_and(|d| d.is_verified());
    Ok(SecurityStatus {
        cross_signing,
        can_sign,
        this_verified,
    })
}

/// Crea l'identità di firma incrociata dell'account (solo se non esiste ancora: rifarla
/// renderebbe non verificate tutte le sessioni). Il server chiede la password.
pub async fn enable_cross_signing(client: &Client, password: &str) -> anyhow::Result<()> {
    let enc = client.encryption();
    let session = match enc.bootstrap_cross_signing_if_needed(None).await {
        Ok(()) => return Ok(()),
        Err(e) => match e.as_uiaa_response() {
            Some(info) => info.session.clone(),
            None => return Err(anyhow::anyhow!("{e}")),
        },
    };
    match enc
        .bootstrap_cross_signing(Some(password_auth(client, password, session)))
        .await
    {
        Ok(()) => Ok(()),
        Err(e) if e.as_uiaa_response().is_some() => anyhow::bail!("password errata"),
        Err(e) => Err(anyhow::anyhow!("{e}")),
    }
}

/// Foto profilo di un utente come `data:` URL (le immagini dei media Matrix richiedono
/// l'autenticazione, quindi un `<img src>` non le caricherebbe). Si scarica una miniatura
/// 96×96, tenuta anche nella cache dei media dell'SDK. `None` se l'utente non ha foto.
pub async fn avatar_data_url(client: &Client, user_id: &str) -> anyhow::Result<Option<String>> {
    use matrix_sdk::{
        media::{MediaFormat, MediaRequestParameters, MediaThumbnailSettings},
        ruma::{api::client::profile::get_avatar_url, events::room::MediaSource},
    };
    let uid = UserId::parse(user_id)?;
    #[allow(deprecated)] // come in matrix-sdk: il campo singolo regge `{"avatar_url":null}`
    let res = client
        .send(get_avatar_url::v3::Request::new(uid))
        .await
        .mx()?;
    let Some(mxc) = res.avatar_url else {
        return Ok(None);
    };
    let media = client.media();
    let thumb = MediaRequestParameters {
        source: MediaSource::Plain(mxc.clone()),
        format: MediaFormat::Thumbnail(MediaThumbnailSettings::new(96u32.into(), 96u32.into())),
    };
    let bytes = match media.get_media_content(&thumb, true).await {
        Ok(b) => b,
        // Server senza miniature: si usa l'originale (caricato già piccolo).
        Err(_) => {
            let file = MediaRequestParameters {
                source: MediaSource::Plain(mxc),
                format: MediaFormat::File,
            };
            media.get_media_content(&file, true).await.mx()?
        }
    };
    Ok(Some(data_url(&bytes)))
}

/// `data:` URL di un'immagine, con il tipo riconosciuto dai primi byte.
pub fn data_url(bytes: &[u8]) -> String {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let mime = match bytes {
        [0x89, b'P', b'N', b'G', ..] => "image/png",
        [0xff, 0xd8, ..] => "image/jpeg",
        [b'G', b'I', b'F', ..] => "image/gif",
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'E',
            b'B',
            b'P',
            ..,
        ] => "image/webp",
        _ => "application/octet-stream",
    };
    format!("data:{mime};base64,{}", STANDARD.encode(bytes))
}

/// Carica e imposta la foto profilo; `None` la toglie.
pub async fn set_avatar(client: &Client, image: Option<(String, Vec<u8>)>) -> anyhow::Result<()> {
    let account = client.account();
    match image {
        Some((mime, data)) => {
            let mime: mime::Mime = mime.parse()?;
            account.upload_avatar(&mime, data).await.mx()?;
        }
        None => account.set_avatar_url(None).await.mx()?,
    }
    Ok(())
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
    let list = client.devices().await.mx()?.devices;
    let mut out: Vec<DeviceInfo> = Vec::with_capacity(list.len());
    for d in list {
        let verified = match client.user_id() {
            Some(u) => match client.encryption().get_device(u, &d.device_id).await {
                Ok(Some(dev)) => Some(dev.is_verified()),
                _ => None,
            },
            None => None,
        };
        out.push(DeviceInfo {
            current: Some(d.device_id.to_string()) == mine,
            device_id: d.device_id.to_string(),
            name: d.display_name,
            last_seen_ip: d.last_seen_ip,
            last_seen_ts: d.last_seen_ts.map(|t| u64::from(t.0)),
            verified,
        });
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percorsi_degli_allegati() {
        let small = attachment_path("!r", "__chat", "a.png", b"x");
        assert!(small.starts_with("__chat/") && small.ends_with("-a.png"));
        assert_eq!(small.len(), "__chat/".len() + 16 + "-a.png".len());
        assert_ne!(small, attachment_path("!r", "__chat", "a.png", b"x"));
        // I file grandi riusano il percorso finché l'upload non riesce.
        let big = vec![0u8; crate::api::MULTIPART_THRESHOLD + 1];
        let first = attachment_path("!r", "__chat", "v.mp4", &big);
        assert_eq!(first, attachment_path("!r", "__chat", "v.mp4", &big));
        assert_ne!(first, attachment_path("!altra", "__chat", "v.mp4", &big));
        attachment_done(&first);
        assert_ne!(first, attachment_path("!r", "__chat", "v.mp4", &big));
    }

    #[test]
    fn gif_solo_da_klipy() {
        assert!(is_gif_url("https://static.klipy.com/a.webp"));
        assert!(!is_gif_url("http://static.klipy.com/a.webp"));
        assert!(!is_gif_url("https://klipy.com.example.org/a.webp"));
        assert!(!is_gif_url("https://example.org/?klipy.com"));
    }

    #[test]
    fn avviso_di_chiamata() {
        let v = json!({
            "type": RTC_NOTIFICATION_TYPE, "event_id": "$e", "sender": "@a:x",
            "origin_server_ts": 1000,
            "content": { "notification_type": "ring", "sender_ts": 999, "lifetime": 30000 }
        });
        let n = parse_call_notify("!r:x", &v).unwrap();
        assert!(n.ring);
        assert!(!n.expired(30_000));
        assert!(n.expired(31_001));

        let old = json!({
            "type": "org.matrix.msc4075.call.notify", "event_id": "$f", "sender": "@a:x",
            "origin_server_ts": 1, "content": { "notify_type": "notify", "application": "m.call" }
        });
        let n = parse_call_notify("!r:x", &old).unwrap();
        assert!(!n.ring);
        assert_eq!(n.lifetime, RING_LIFETIME_MS);

        let msg =
            json!({ "type": "m.room.message", "event_id": "$g", "sender": "@a:x", "content": {} });
        assert!(parse_call_notify("!r:x", &msg).is_none());
    }

    #[test]
    fn invito_personale_in_chiamata() {
        let v = json!({
            "type": RTC_NOTIFICATION_TYPE, "event_id": "$e", "sender": "@a:x", "origin_server_ts": 1,
            "content": { "notification_type": "ring", "lifetime": 30000,
                "m.mentions": { "user_ids": ["@b:x"], "room": false } }
        });
        assert_eq!(parse_call_notify("!r:x", &v).unwrap().targets, vec!["@b:x"]);
        let all = json!({
            "type": RTC_NOTIFICATION_TYPE, "event_id": "$e", "sender": "@a:x", "origin_server_ts": 1,
            "content": { "notification_type": "notification",
                "m.mentions": { "user_ids": [], "room": true } }
        });
        assert!(parse_call_notify("!r:x", &all).unwrap().targets.is_empty());
    }

    #[test]
    fn risposte() {
        let raw = |content: Value| {
            let ev = json!({ "type": "m.room.message", "event_id": "$r", "sender": "@a:x",
                "origin_server_ts": 1, "content": content });
            Raw::from_json(serde_json::value::to_raw_value(&ev).unwrap())
        };
        let item = parse_event(
            "!r:x",
            &raw(json!({ "msgtype": "m.text",
                "body": "> <@b:x> ciao\n> seconda riga\n\nrisposta",
                "m.relates_to": { "m.in_reply_to": { "event_id": "$orig" } } })),
        )
        .unwrap();
        let ItemKind::Message { body, reply_to, .. } = item.kind else {
            panic!("non è un messaggio")
        };
        assert_eq!(reply_to.as_deref(), Some("$orig"));
        assert_eq!(body, "risposta");

        // Ripiego dei thread: non è una risposta, e la citazione resta.
        let item = parse_event(
            "!r:x",
            &raw(json!({ "msgtype": "m.text", "body": "> citazione vera",
                "m.relates_to": { "rel_type": "m.thread", "event_id": "$t", "is_falling_back": true,
                    "m.in_reply_to": { "event_id": "$last" } } })),
        )
        .unwrap();
        let ItemKind::Message { body, reply_to, .. } = item.kind else {
            panic!("non è un messaggio")
        };
        assert!(reply_to.is_none());
        assert_eq!(body, "> citazione vera");

        let mut c = json!({ "msgtype": "m.text", "body": "ok", "m.mentions": {} });
        add_reply(&mut c, "$orig", "@b:x", "@a:x");
        assert_eq!(c["m.relates_to"]["m.in_reply_to"]["event_id"], "$orig");
        assert_eq!(c["m.mentions"]["user_ids"], json!(["@b:x"]));
        let mut c = json!({ "body": "ok" });
        add_reply(&mut c, "$orig", "@a:x", "@a:x");
        assert!(c["m.mentions"].is_null());
    }
}
