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

// ---------- File di stanza ----------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FileEntry {
    /// Percorso relativo alla radice della cartella della stanza.
    pub path: String,
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    pub last_modified: Option<String>,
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

/// Tipo di evento Matrix custom usato per i post della bacheca.
pub const BOARD_POST_EVENT_TYPE: &str = "it.faxmachine.board.post";
