//! DTO condivisi tra il backend (`server`) e il client (`app`).
use serde::{Deserialize, Serialize};

/// Il client ottiene un OpenID token dal proprio homeserver Matrix
/// (`POST /_matrix/client/v3/user/{userId}/openid/request_token`)
/// e lo scambia con una sessione del backend.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionRequest {
    pub openid_token: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionResponse {
    pub token: String,
    pub user_id: String,
    pub is_admin: bool,
    pub expires_in: u64,
    /// Account di servizio del backend: va invitato nelle stanze per
    /// abilitare cartella file e videochiamate.
    pub service_user_id: String,
    /// Il server ha una chiave KLIPY: si possono cercare e inviare GIF.
    #[serde(default)]
    pub gifs: bool,
    /// Il server ha un token di Puter: ci sono i comandi AI della chat.
    #[serde(default)]
    pub ai: bool,
}

// ---------- Amministrazione utenti ----------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UserSummary {
    pub user_id: String,
    pub displayname: Option<String>,
    pub admin: bool,
    pub deactivated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateUserRequest {
    /// Localpart, es. `mario.rossi`
    pub username: String,
    pub password: String,
    pub displayname: Option<String>,
    #[serde(default)]
    pub admin: bool,
}

/// Nuova password scelta da un admin per un altro utente.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResetPasswordRequest {
    pub password: String,
    /// Chiude tutte le sessioni aperte dell'utente.
    #[serde(default)]
    pub logout: bool,
}

/// Concede o revoca il ruolo di amministratore del server.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SetAdminRequest {
    pub admin: bool,
}

// ---------- Anteprime dei link e GIF ----------

/// Anteprima di una pagina web (tag Open Graph), mostrata sotto i messaggi con un link.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct LinkPreview {
    /// URL finale, dopo i redirect.
    pub url: String,
    pub site_name: Option<String>,
    pub title: Option<String>,
    pub description: Option<String>,
    /// Immagine (URL assoluto `https`), se la pagina ne dichiara una.
    pub image: Option<String>,
    /// Il link punta direttamente a un'immagine (`image` è il link stesso): in chat si
    /// mostra l'immagine, non la scheda della pagina.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_image: bool,
}

/// Una GIF di KLIPY: `url` per il messaggio, `preview` (più leggera) per la griglia.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Gif {
    pub id: String,
    pub title: String,
    pub url: String,
    pub width: u32,
    pub height: u32,
    pub preview: String,
    pub preview_width: u32,
    pub preview_height: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GifPage {
    pub gifs: Vec<Gif>,
    /// Numero (da 1) della pagina successiva, `None` se non ce ne sono altre.
    pub next: Option<u32>,
}

// ---------- AI (Puter) ----------

/// Lunghezze massime, in caratteri: descrizione di un'immagine, domanda, testo da leggere
/// (~20 s: in chiamata una voce si ferma dopo 30).
pub const AI_IMAGE_MAX: usize = 1000;
pub const AI_ASK_MAX: usize = 4000;
pub const AI_SPEECH_MAX: usize = 300;

/// Richiesta di `POST /api/ai/{image,ask,speech}`. Immagine e voce rispondono col file.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiRequest {
    pub prompt: String,
}

/// Risposta di `POST /api/ai/ask`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiAnswer {
    pub text: String,
}

// ---------- File di stanza ----------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FileEntry {
    /// Percorso relativo alla radice della cartella della stanza.
    pub path: String,
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    pub last_modified: Option<String>,
    /// Chi ha caricato il file: solo per i suoni della soundboard, se noto.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
}

/// Cartella della stanza con i suoni della soundboard caricati dagli utenti.
pub const SOUNDBOARD_FOLDER: &str = "__soundboard";

/// Un suono della stanza lo modificano (rinomina, sostituzione, eliminazione) chi l'ha
/// caricato e i proprietari della stanza. `owner` manca per i suoni caricati prima che lo si
/// registrasse: quelli solo i proprietari.
pub fn can_edit_sound(owner: Option<&str>, user: &str, power: i64) -> bool {
    power >= OWNER_POWER || (power >= MEMBER_POWER && owner == Some(user))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileListing {
    pub prefix: String,
    pub entries: Vec<FileEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UploadUrlRequest {
    pub path: String,
    pub content_type: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PresignedUrl {
    pub url: String,
    pub method: String,
    pub expires_in: u64,
}

/// Avvio (o ripresa) di un upload multipart, per i file grandi.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MultipartStartRequest {
    pub path: String,
    pub content_type: Option<String>,
}

/// Una parte già caricata su S3 (numerata da 1).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UploadedPart {
    pub number: i32,
    /// ETag restituito da S3, senza virgolette (per una parte è l'MD5 esadecimale).
    pub etag: String,
    pub size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MultipartUpload {
    pub upload_id: String,
    /// Parti già presenti: non vuoto se si riprende un upload interrotto.
    pub parts: Vec<UploadedPart>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MultipartPartsRequest {
    pub path: String,
    pub upload_id: String,
    pub numbers: Vec<i32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MultipartPartUrl {
    pub number: i32,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MultipartCompleteRequest {
    pub path: String,
    pub upload_id: String,
    pub parts: Vec<UploadedPart>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MultipartAbortRequest {
    pub path: String,
    pub upload_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateFolderRequest {
    pub path: String,
}

/// Rinomina (o sposta) un file, o una cartella se i percorsi finiscono con `/`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RenameRequest {
    pub from: String,
    pub to: String,
}

// ---------- Chiamate (LiveKit SFU) ----------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CallToken {
    /// URL websocket del server LiveKit (es. `wss://rtc.example.org`)
    pub url: String,
    pub token: String,
    pub room: String,
}

/// Chi è collegato in questo momento alla chiamata di una stanza.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CallParticipants {
    /// MXID distinti dei partecipanti, in ordine di ingresso.
    pub users: Vec<String>,
}

/// Richiesta di spegnere il microfono di un partecipante per tutti (moderatori).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MuteParticipantRequest {
    /// Identità LiveKit del partecipante (`mxid|nanos`).
    pub identity: String,
}

// ---------- Canali ----------

/// Nuovo canale di una stanza (solo moderatori e proprietari).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateChannelRequest {
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChannelCreated {
    pub room_id: String,
}

/// Livello di potere dei ruoli di una stanza (come i ruoli di un server Discord).
/// I creatori delle stanze v12 hanno potere illimitato e contano come proprietari.
pub const OWNER_POWER: i64 = 100;
pub const MODERATOR_POWER: i64 = 50;
pub const MEMBER_POWER: i64 = 0;
/// Gli ospiti leggono, scrivono in chat e commentano, ma non pubblicano post, non
/// invitano e non creano canali.
pub const GUEST_POWER: i64 = -10;

/// Tipo di evento Matrix custom usato per i post della bacheca.
pub const BOARD_POST_EVENT_TYPE: &str = "it.faxmachine.board.post";

// ---------- Link d'invito alle stanze ----------

/// Durate ammesse per un link d'invito, in secondi: 1 ora (predefinita), 24 ore,
/// 1 settimana, 1 mese.
pub const INVITE_TTLS: [u64; 4] = [3600, 86_400, 7 * 86_400, 30 * 86_400];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateInviteRequest {
    /// Validità in secondi, una di [`INVITE_TTLS`].
    pub ttl: u64,
}

/// Link d'invito creato: il token firmato va nell'URL (`?invite=<token>`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InviteLink {
    pub token: String,
    /// Scadenza, in secondi dall'epoca Unix.
    pub expires_at: u64,
}

/// Cosa c'è dietro un link d'invito (anteprima prima di accettare).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InviteInfo {
    pub room_id: String,
    pub room_name: Option<String>,
    pub inviter: String,
    pub expires_at: u64,
    /// Chi apre il link è già nella stanza.
    pub already_member: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InviteAccepted {
    pub room_id: String,
}
