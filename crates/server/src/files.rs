//! Cartella file di ogni stanza su storage S3-compatibile.
//! Gli oggetti stanno sotto `rooms/<room_id codificato>/<percorso>`; i client
//! caricano e scaricano direttamente da S3 tramite URL presigned, il backend
//! controlla solo che chi le chiede sia membro della stanza.
use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use aws_sdk_s3::{
    Client,
    config::{Credentials, Region},
    error::{DisplayErrorContext, ProvideErrorMetadata, SdkError},
    presigning::PresigningConfig,
    types::{
        AbortIncompleteMultipartUpload, BucketLifecycleConfiguration, CompletedMultipartUpload,
        CompletedPart, CorsConfiguration, CorsRule, Delete, ExpirationStatus, LifecycleRule,
        LifecycleRuleFilter, ObjectIdentifier,
    },
};
use axum::{
    Json,
    extract::{Query, State},
    http::StatusCode,
};
use serde::Deserialize;
use shared::{
    CreateFolderRequest, FileEntry, FileListing, MultipartAbortRequest, MultipartCompleteRequest,
    MultipartPartUrl, MultipartPartsRequest, MultipartStartRequest, MultipartUpload, PresignedUrl,
    RenameRequest, SOUNDBOARD_FOLDER, UploadUrlRequest, UploadedPart,
};

use tokio::task::JoinSet;

use crate::{
    SharedState,
    auth::RoomMember,
    config::Config,
    error::{ApiError, ApiResult, detached},
};

const PRESIGN_TTL: Duration = Duration::from_secs(15 * 60);
/// Giorni dopo cui S3 elimina un upload multipart mai completato.
const MULTIPART_KEEP_DAYS: i32 = 7;
/// Massimo di URL di parti firmati per richiesta.
const MAX_PART_URLS: usize = 100;
/// Finestra degli URL inline (anteprime media in chat e bacheca). Dentro la stessa
/// finestra lo stesso file ha sempre lo stesso URL, quindi il browser lo prende dalla
/// cache invece di riscaricarlo a ogni cambio stanza. Ogni URL vale da 1 a 2 finestre.
const INLINE_WINDOW: u64 = 60 * 60;

/// Inizio della finestra corrente e validità residua (s) di un URL inline firmato ora.
fn inline_window(now_secs: u64) -> (u64, u64) {
    let start = now_secs - now_secs % INLINE_WINDOW;
    (start, start + 2 * INLINE_WINDOW - now_secs)
}

/// Tipo dei file che il browser può aprire (`inline`), dall'estensione. Il tipo lo decide
/// il server e non chi carica: un HTML rinominato in `.png` non viene eseguito. Tutto il
/// resto (HTML, SVG, XML, sconosciuti) si scarica sempre.
fn inline_type(path: &str) -> Option<&'static str> {
    let name = path.rsplit('/').next().unwrap_or(path);
    let (_, ext) = name.rsplit_once('.')?;
    Some(match ext.to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "bmp" => "image/bmp",
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "ogv" => "video/ogg",
        "mp3" => "audio/mpeg",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "wav" => "audio/wav",
        "m4a" => "audio/mp4",
        "aac" => "audio/aac",
        "flac" => "audio/flac",
        // Il visualizzatore PDF del browser è isolato dalla pagina; serve all'anteprima.
        "pdf" => "application/pdf",
        _ => return None,
    })
}

const FOLDER_MARKER: &str = ".keep";

pub struct Storage {
    /// Client per le operazioni server-side (rete interna).
    internal: Client,
    /// Client usato solo per firmare URL con l'host pubblico.
    public: Client,
    bucket: String,
    cors_origins: Vec<String>,
}

fn s3_client(cfg: &Config, endpoint: &str) -> Client {
    let conf = aws_sdk_s3::config::Builder::new()
        .endpoint_url(endpoint)
        .region(Region::new(cfg.s3_region.clone()))
        .credentials_provider(Credentials::new(
            &cfg.s3_access_key,
            &cfg.s3_secret_key,
            None,
            None,
            "static",
        ))
        .force_path_style(true)
        .build();
    Client::from_conf(conf)
}

impl Storage {
    pub fn new(cfg: &Config) -> Self {
        Self {
            internal: s3_client(cfg, &cfg.s3_endpoint),
            public: s3_client(cfg, &cfg.s3_public_endpoint),
            bucket: cfg.s3_bucket.clone(),
            cors_origins: cfg.s3_cors_origins.clone(),
        }
    }

    pub async fn ensure_bucket(&self) -> anyhow::Result<()> {
        if self
            .internal
            .head_bucket()
            .bucket(&self.bucket)
            .send()
            .await
            .is_err()
        {
            tracing::info!("creo il bucket {}", self.bucket);
            self.internal
                .create_bucket()
                .bucket(&self.bucket)
                .send()
                .await?;
        }
        // I client caricano/scaricano direttamente da S3: serve CORS sul bucket.
        let rule = CorsRule::builder()
            .set_allowed_origins(Some(self.cors_origins.clone()))
            .allowed_methods("GET")
            .allowed_methods("PUT")
            .allowed_methods("HEAD")
            .allowed_headers("*")
            .expose_headers("ETag")
            .max_age_seconds(3600)
            .build()?;
        let cors = CorsConfiguration::builder().cors_rules(rule).build()?;
        if let Err(e) = self
            .internal
            .put_bucket_cors()
            .bucket(&self.bucket)
            .cors_configuration(cors)
            .send()
            .await
        {
            tracing::warn!(
                "impossibile impostare CORS sul bucket (configuralo sul provider S3): {e}"
            );
        }
        // Gli upload multipart abbandonati occupano spazio finché non si chiudono: si
        // eliminano dopo qualche giorno (chi riprende entro allora non perde nulla).
        let rule = LifecycleRule::builder()
            .id("fax-multipart-abbandonati")
            .status(ExpirationStatus::Enabled)
            .filter(LifecycleRuleFilter::builder().prefix("rooms/").build())
            .abort_incomplete_multipart_upload(
                AbortIncompleteMultipartUpload::builder()
                    .days_after_initiation(MULTIPART_KEEP_DAYS)
                    .build(),
            )
            .build()?;
        if let Err(e) = self
            .internal
            .put_bucket_lifecycle_configuration()
            .bucket(&self.bucket)
            .lifecycle_configuration(
                BucketLifecycleConfiguration::builder()
                    .rules(rule)
                    .build()?,
            )
            .send()
            .await
        {
            tracing::warn!("impossibile impostare la pulizia degli upload multipart: {e}");
        }
        Ok(())
    }
}

fn room_root(room_id: &str) -> String {
    format!("rooms/{}/", urlencoding::encode(room_id))
}

/// Normalizza un percorso relativo rifiutando traversal e segmenti vuoti.
/// `allow_dir` permette lo `/` finale (cartelle).
fn clean_path(p: &str, allow_dir: bool) -> ApiResult<String> {
    let p = p.trim_start_matches('/');
    if p.is_empty() {
        return Ok(String::new());
    }
    let is_dir = p.ends_with('/');
    if is_dir && !allow_dir {
        return Err(ApiError::BadRequest(
            "atteso un file, non una cartella".into(),
        ));
    }
    let body = p.trim_end_matches('/');
    if body.len() > 900 {
        return Err(ApiError::BadRequest("percorso troppo lungo".into()));
    }
    for seg in body.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." || seg.contains('\\') {
            return Err(ApiError::BadRequest(format!("percorso non valido: {p}")));
        }
    }
    Ok(if is_dir {
        format!("{body}/")
    } else {
        body.to_string()
    })
}

/// Errore di una richiesta a S3: ciò che non esiste diventa `NotFound`.
fn s3_err<E, R>(e: SdkError<E, R>) -> ApiError
where
    E: ProvideErrorMetadata + std::error::Error + 'static,
    R: std::fmt::Debug + 'static,
{
    match e.code() {
        Some("NoSuchKey" | "NotFound") => ApiError::NotFound("file non trovato".into()),
        Some("NoSuchUpload") => {
            ApiError::NotFound("caricamento non trovato: ricomincia da capo".into())
        }
        Some("PreconditionFailed") => already_exists(),
        _ => ApiError::Upstream(format!("s3: {}", DisplayErrorContext(&e))),
    }
}

/// Errore nella costruzione di una richiesta (non arriva a S3).
fn s3_build_err<E: std::fmt::Display>(e: E) -> ApiError {
    ApiError::Upstream(format!("s3: {e}"))
}

fn already_exists() -> ApiError {
    ApiError::Conflict("esiste già un file con questo nome".into())
}

/// Copie contemporanee in una rinomina.
const COPY_PARALLEL: usize = 8;
/// Massimo di chiavi per `DeleteObjects`.
const DELETE_BATCH: usize = 1000;

impl Storage {
    /// `Ok(false)` solo se S3 dice che l'oggetto non c'è; gli altri errori si propagano.
    async fn exists(&self, key: &str) -> ApiResult<bool> {
        let head = self.internal.head_object().bucket(&self.bucket).key(key);
        match head.send().await.map_err(s3_err) {
            Ok(_) => Ok(true),
            Err(ApiError::NotFound(_)) => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// Tutte le chiavi con il prefisso dato.
    async fn keys(&self, prefix: &str) -> ApiResult<Vec<String>> {
        let mut pages = self
            .internal
            .list_objects_v2()
            .bucket(&self.bucket)
            .prefix(prefix)
            .into_paginator()
            .send();
        let mut keys = Vec::new();
        while let Some(page) = pages.next().await {
            let page = page.map_err(s3_err)?;
            keys.extend(
                page.contents()
                    .iter()
                    .filter_map(|o| o.key())
                    .map(String::from),
            );
        }
        Ok(keys)
    }

    /// Chi ha caricato i suoni della stanza (nome del file → MXID), o solo il suono `name`.
    async fn sound_owners(
        &self,
        room_id: &str,
        name: Option<&str>,
    ) -> ApiResult<HashMap<String, String>> {
        let root = format!("{}{SOUND_OWNERS}", room_root(room_id));
        let prefix = name.map_or_else(|| root.clone(), |n| format!("{root}{n}/"));
        let keys = self.keys(&prefix).await?;
        Ok(keys
            .iter()
            .filter_map(|k| {
                let (name, user) = k.strip_prefix(&root)?.split_once('/')?;
                Some((name.to_string(), urlencoding::decode(user).ok()?.into()))
            })
            .collect())
    }

    /// Dimentica chi ha caricato il suono `name`.
    async fn forget_sound_owner(&self, room_id: &str, name: &str) -> ApiResult<()> {
        let prefix = format!("{}{SOUND_OWNERS}{name}/", room_root(room_id));
        let keys = self.keys(&prefix).await?;
        self.delete_all(&keys).await
    }

    /// Byte occupati dagli oggetti con il prefisso dato.
    async fn size(&self, prefix: &str) -> ApiResult<u64> {
        let mut pages = self
            .internal
            .list_objects_v2()
            .bucket(&self.bucket)
            .prefix(prefix)
            .into_paginator()
            .send();
        let mut total = 0;
        while let Some(page) = pages.next().await {
            let page = page.map_err(s3_err)?;
            total += page.contents().iter().filter_map(|o| o.size()).sum::<i64>();
        }
        Ok(total.max(0) as u64)
    }

    /// Copia le coppie (vecchia, nuova), al massimo [`COPY_PARALLEL`] per volta. Restituisce
    /// quelle riuscite e il primo errore; dopo un errore non ne avvia altre.
    async fn copy_all(&self, moves: Vec<Move>) -> (Vec<Move>, Option<ApiError>) {
        let mut todo = moves.into_iter();
        let mut running = JoinSet::new();
        let (mut done, mut error) = (Vec::new(), None);
        loop {
            while error.is_none() && running.len() < COPY_PARALLEL {
                let Some(m) = todo.next() else { break };
                let req = self
                    .internal
                    .copy_object()
                    .bucket(&self.bucket)
                    .copy_source(copy_source(&self.bucket, &m.old))
                    .key(&m.new);
                running.spawn(async move { (req.send().await.map_err(s3_err), m) });
            }
            match running.join_next().await {
                None => return (done, error),
                Some(Ok((Ok(_), m))) => done.push(m),
                Some(Ok((Err(ApiError::NotFound(_)), m))) if m.optional => {}
                Some(Ok((Err(e), _))) => error = error.or(Some(e)),
                Some(Err(e)) => error = error.or(Some(ApiError::Internal(e.into()))),
            }
        }
    }

    /// Cancella le chiavi a blocchi. S3 risponde 200 anche se alcune non si cancellano:
    /// quelle si registrano e l'esito è un errore, ma i blocchi si provano tutti.
    async fn delete_all(&self, keys: &[String]) -> ApiResult<()> {
        let mut failed = 0;
        for batch in keys.chunks(DELETE_BATCH) {
            let ids = batch
                .iter()
                .map(|k| ObjectIdentifier::builder().key(k).build())
                .collect::<Result<Vec<_>, _>>()
                .map_err(s3_build_err)?;
            let del = Delete::builder()
                .set_objects(Some(ids))
                .build()
                .map_err(s3_build_err)?;
            let req = self
                .internal
                .delete_objects()
                .bucket(&self.bucket)
                .delete(del);
            match req.send().await.map_err(s3_err) {
                Ok(res) => {
                    for e in res.errors() {
                        tracing::error!(
                            key = e.key().unwrap_or_default(),
                            code = e.code().unwrap_or_default(),
                            "S3: oggetto non cancellato"
                        );
                    }
                    failed += res.errors().len();
                }
                Err(e) => {
                    tracing::error!("S3: blocco di {} oggetti non cancellato: {e}", batch.len());
                    failed += batch.len();
                }
            }
        }
        if failed > 0 {
            return Err(ApiError::Upstream(format!(
                "s3: {failed} oggetti non cancellati"
            )));
        }
        Ok(())
    }
}

/// Una copia da fare in una rinomina (chiavi S3 complete).
struct Move {
    old: String,
    new: String,
    /// L'originale può mancare (anteprime delle immagini).
    optional: bool,
}

#[derive(Deserialize)]
pub struct PathQuery {
    #[serde(default)]
    pub path: String,
    /// Per i download: `true` serve il file `inline` (anteprime media in chat)
    /// invece che come allegato.
    #[serde(default)]
    pub inline: bool,
}

pub async fn list(
    State(st): State<SharedState>,
    RoomMember { room_id, .. }: RoomMember,
    Query(q): Query<PathQuery>,
) -> ApiResult<Json<FileListing>> {
    let mut prefix = clean_path(&q.path, true)?;
    if !prefix.is_empty() && !prefix.ends_with('/') {
        prefix.push('/');
    }
    let root = room_root(&room_id);
    let full = format!("{root}{prefix}");

    let mut entries = Vec::new();
    let mut pages = st
        .storage
        .internal
        .list_objects_v2()
        .bucket(&st.storage.bucket)
        .prefix(&full)
        .delimiter("/")
        .into_paginator()
        .send();
    while let Some(page) = pages.next().await {
        let page = page.map_err(s3_err)?;
        for cp in page.common_prefixes() {
            if let Some(p) = cp.prefix() {
                let rel = p.strip_prefix(&root).unwrap_or(p).to_string();
                if rel == SOUND_OWNERS {
                    continue;
                }
                let name = rel
                    .trim_end_matches('/')
                    .rsplit('/')
                    .next()
                    .unwrap_or("")
                    .to_string();
                entries.push(FileEntry {
                    path: rel,
                    name,
                    is_dir: true,
                    size: 0,
                    last_modified: None,
                    owner: None,
                });
            }
        }
        for obj in page.contents() {
            let Some(key) = obj.key() else { continue };
            let rel = key.strip_prefix(&root).unwrap_or(key).to_string();
            let name = rel.rsplit('/').next().unwrap_or("").to_string();
            if name.is_empty() || name == FOLDER_MARKER {
                continue;
            }
            entries.push(FileEntry {
                path: rel,
                name,
                is_dir: false,
                size: obj.size().unwrap_or(0).max(0) as u64,
                last_modified: obj.last_modified().map(|d| d.to_string()),
                owner: None,
            });
        }
    }
    if prefix.trim_end_matches('/') == SOUNDBOARD_FOLDER {
        let mut owners = st.storage.sound_owners(&room_id, None).await?;
        for e in entries.iter_mut().filter(|e| !e.is_dir) {
            e.owner = owners.remove(&e.name);
        }
    }
    entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then(a.name.cmp(&b.name)));
    Ok(Json(FileListing { prefix, entries }))
}

pub async fn upload_url(
    State(st): State<SharedState>,
    member: RoomMember,
    Json(req): Json<UploadUrlRequest>,
) -> ApiResult<Json<PresignedUrl>> {
    let path = clean_path(&req.path, false)?;
    if path.is_empty() {
        return Err(ApiError::BadRequest("percorso vuoto".into()));
    }
    check_upload(&st, &member, &path).await?;
    let room_id = member.room_id.clone();
    let key = format!("{}{path}", room_root(&room_id));
    check_free(&st, &path, &key).await?;
    claim_sound(&st, &member.user.user_id, &room_id, &path).await?;
    let mut op = st
        .storage
        .public
        .put_object()
        .bucket(&st.storage.bucket)
        .key(key);
    if let Some(ct) = req.content_type {
        op = op.content_type(ct);
    }
    let presigned = op
        .presigned(PresigningConfig::expires_in(PRESIGN_TTL).map_err(s3_build_err)?)
        .await
        .map_err(s3_err)?;
    Ok(Json(PresignedUrl {
        url: presigned.uri().to_string(),
        method: "PUT".into(),
        expires_in: PRESIGN_TTL.as_secs(),
    }))
}

/// Sotto questo livello si è ospiti (vedi `Role::Guest` del client).
const MEMBER_POWER: i64 = 0;
/// S3 vuole parti di almeno 5 MiB, tranne l'ultima.
const MIN_PART: u64 = 5 << 20;

fn too_big(max: u64) -> ApiError {
    ApiError::BadRequest(format!(
        "file troppo grande: il massimo è {} MiB",
        max >> 20
    ))
}

/// Gli ospiti caricano file solo nella chat; per tutti vale lo spazio massimo della stanza.
async fn check_upload(st: &SharedState, member: &RoomMember, path: &str) -> ApiResult<()> {
    if !path.starts_with("__chat/") && member.power(st).await? < MEMBER_POWER {
        return Err(ApiError::Forbidden);
    }
    if in_soundboard(path) {
        let name = sound_name(path).ok_or_else(not_a_sound)?;
        // Caricare con lo stesso nome vuol dire sostituire il suono di qualcuno.
        let key = format!("{}{path}", room_root(&member.room_id));
        if st.storage.exists(&key).await? {
            check_sound(st, member, name).await?;
        }
    }
    let quota = st.cfg.room_quota_bytes;
    if quota > 0 && st.usage.get(&st.storage, &member.room_id).await? >= quota {
        return Err(ApiError::BadRequest(format!(
            "la stanza ha esaurito lo spazio per i file ({} MiB): eliminane qualcuno",
            quota >> 20
        )));
    }
    Ok(())
}

/// Chi ha caricato i suoni: un oggetto vuoto `{file}/{MXID codificato}` per suono. Sta nella
/// chiave e non nei metadati del file perché i file li carica il client con un URL firmato
/// (le versioni vecchie non manderebbero l'header) e perché così basta un elenco.
const SOUND_OWNERS: &str = "__soundboard/.owners/";

/// Il percorso è la cartella della soundboard o sta al suo interno.
fn in_soundboard(path: &str) -> bool {
    path.split('/').next() == Some(SOUNDBOARD_FOLDER)
}

/// Nome del file se `path` è un suono (direttamente nella cartella, non nascosto).
fn sound_name(path: &str) -> Option<&str> {
    let name = path.strip_prefix(SOUNDBOARD_FOLDER)?.strip_prefix('/')?;
    (!name.is_empty() && !name.contains('/') && !name.starts_with('.')).then_some(name)
}

fn not_a_sound() -> ApiError {
    ApiError::BadRequest("i suoni stanno direttamente nella cartella della soundboard".into())
}

/// Solo chi ha caricato il suono e i proprietari della stanza.
async fn check_sound(st: &SharedState, member: &RoomMember, name: &str) -> ApiResult<()> {
    let owners = st.storage.sound_owners(&member.room_id, Some(name)).await?;
    let owner = owners.get(name).map(String::as_str);
    if !shared::can_edit_sound(owner, &member.user.user_id, member.power(st).await?) {
        return Err(ApiError::Forbidden);
    }
    Ok(())
}

/// Registra chi carica un suono nuovo. Sostituendone uno resta il primo.
async fn claim_sound(st: &SharedState, user: &str, room_id: &str, path: &str) -> ApiResult<()> {
    let Some(name) = sound_name(path) else {
        return Ok(());
    };
    let key = format!("{}{path}", room_root(room_id));
    if st.storage.exists(&key).await? {
        return Ok(());
    }
    // Un caricamento mai finito può aver lasciato il nome a un altro.
    st.storage.forget_sound_owner(room_id, name).await?;
    put_sound_owner(st, room_id, name, user).await
}

async fn put_sound_owner(st: &SharedState, room_id: &str, name: &str, user: &str) -> ApiResult<()> {
    st.storage
        .internal
        .put_object()
        .bucket(&st.storage.bucket)
        .key(format!(
            "{}{SOUND_OWNERS}{name}/{}",
            room_root(room_id),
            urlencoding::encode(user)
        ))
        .body(Vec::new().into())
        .send()
        .await
        .map_err(s3_err)?;
    Ok(())
}

/// I file li gestiscono i membri; gli allegati di chat e bacheca li eliminano solo i
/// moderatori, perché i messaggi li mostrano ancora.
async fn check_manage(st: &SharedState, member: &RoomMember, path: &str) -> ApiResult<()> {
    let min = if attachment(path) {
        shared::MODERATOR_POWER
    } else {
        MEMBER_POWER
    };
    if member.power(st).await? < min {
        return Err(ApiError::Forbidden);
    }
    match sound_name(path) {
        Some(name) => check_sound(st, member, name).await,
        // La cartella intera, o i dati su chi ha caricato i suoni.
        None if in_soundboard(path) && member.power(st).await? < shared::OWNER_POWER => {
            Err(ApiError::Forbidden)
        }
        None => Ok(()),
    }
}

/// Spazio occupato dalle stanze, tenuto un minuto: per calcolarlo si elencano tutti i file.
/// Il limite quindi non è esatto, ma basta a fermare chi riempie il disco.
#[derive(Default)]
pub struct Usage(Mutex<HashMap<String, (Instant, u64)>>);

impl Usage {
    const TTL: Duration = Duration::from_secs(60);

    async fn get(&self, storage: &Storage, room_id: &str) -> ApiResult<u64> {
        if let Some((at, bytes)) = self.0.lock().unwrap().get(room_id)
            && at.elapsed() < Self::TTL
        {
            return Ok(*bytes);
        }
        let bytes = storage.size(&room_root(room_id)).await?;
        let mut m = self.0.lock().unwrap();
        m.retain(|_, (at, _)| at.elapsed() < Self::TTL);
        m.insert(room_id.to_string(), (Instant::now(), bytes));
        Ok(bytes)
    }

    /// Dopo un'eliminazione lo spazio liberato conta subito.
    fn forget(&self, room_id: &str) {
        self.0.lock().unwrap().remove(room_id);
    }
}

/// Gli allegati di chat e bacheca non si sovrascrivono: i messaggi puntano ai percorsi.
/// `key` è la chiave S3 di `path`.
async fn check_free(st: &SharedState, path: &str, key: &str) -> ApiResult<()> {
    if attachment(path) && st.storage.exists(key).await? {
        return Err(already_exists());
    }
    Ok(())
}

/// Chiave S3 di un file della stanza, dal percorso chiesto dal client.
fn file_key(room_id: &str, path: &str) -> ApiResult<String> {
    let path = clean_path(path, false)?;
    if path.is_empty() {
        return Err(ApiError::BadRequest("percorso vuoto".into()));
    }
    Ok(format!("{}{path}", room_root(room_id)))
}

fn trim_etag(e: &str) -> String {
    e.trim_matches('"').to_string()
}

/// Parti di un upload multipart già arrivate a S3.
async fn uploaded_parts(
    st: &SharedState,
    key: &str,
    upload_id: &str,
) -> ApiResult<Vec<UploadedPart>> {
    let mut parts = Vec::new();
    let mut marker: Option<String> = None;
    loop {
        let res = st
            .storage
            .internal
            .list_parts()
            .bucket(&st.storage.bucket)
            .key(key)
            .upload_id(upload_id)
            .set_part_number_marker(marker)
            .send()
            .await
            .map_err(s3_err)?;
        parts.extend(res.parts().iter().filter_map(|p| {
            Some(UploadedPart {
                number: p.part_number()?,
                etag: trim_etag(p.e_tag()?),
                size: p.size().unwrap_or_default().max(0) as u64,
            })
        }));
        if res.is_truncated() != Some(true) {
            return Ok(parts);
        }
        marker = res.next_part_number_marker().map(str::to_string);
    }
}

/// Avvia un upload multipart, oppure riprende quello più recente rimasto a metà sullo
/// stesso percorso restituendo le parti già caricate: il client salta quelle uguali.
pub async fn multipart_start(
    State(st): State<SharedState>,
    member: RoomMember,
    Json(req): Json<MultipartStartRequest>,
) -> ApiResult<Json<MultipartUpload>> {
    let key = file_key(&member.room_id, &req.path)?;
    check_upload(&st, &member, &clean_path(&req.path, false)?).await?;
    check_free(&st, &clean_path(&req.path, false)?, &key).await?;
    claim_sound(
        &st,
        &member.user.user_id,
        &member.room_id,
        &clean_path(&req.path, false)?,
    )
    .await?;
    let s3 = &st.storage.internal;
    let bucket = &st.storage.bucket;

    let pending = s3
        .list_multipart_uploads()
        .bucket(bucket)
        .prefix(&key)
        .send()
        .await
        .map_err(s3_err)?;
    let latest = pending
        .uploads()
        .iter()
        .filter(|u| u.key() == Some(key.as_str()))
        .max_by_key(|u| u.initiated().map(|t| t.secs()).unwrap_or_default())
        .and_then(|u| u.upload_id().map(str::to_string));
    if let Some(upload_id) = latest {
        match uploaded_parts(&st, &key, &upload_id).await {
            Ok(parts) => return Ok(Json(MultipartUpload { upload_id, parts })),
            Err(ApiError::NotFound(_)) => {} // sparito nel frattempo: si riparte
            Err(e) => return Err(e),
        }
    }

    let mut op = s3.create_multipart_upload().bucket(bucket).key(&key);
    if let Some(ct) = req.content_type {
        op = op.content_type(ct);
    }
    let created = op.send().await.map_err(s3_err)?;
    let upload_id = created
        .upload_id()
        .ok_or_else(|| ApiError::Upstream("S3 non ha restituito l'upload id".into()))?
        .to_string();
    Ok(Json(MultipartUpload {
        upload_id,
        parts: Vec::new(),
    }))
}

/// URL presigned per caricare le parti indicate.
pub async fn multipart_part_urls(
    State(st): State<SharedState>,
    member: RoomMember,
    Json(req): Json<MultipartPartsRequest>,
) -> ApiResult<Json<Vec<MultipartPartUrl>>> {
    let key = file_key(&member.room_id, &req.path)?;
    check_upload(&st, &member, &clean_path(&req.path, false)?).await?;
    let max = st.cfg.max_file_bytes;
    if max > 0
        && req
            .numbers
            .iter()
            .any(|n| (*n as u64).saturating_sub(1) * MIN_PART > max)
    {
        return Err(too_big(max));
    }
    if req.numbers.len() > MAX_PART_URLS || req.numbers.iter().any(|n| !(1..=10_000).contains(n)) {
        return Err(ApiError::BadRequest("numeri di parte non validi".into()));
    }
    let mut out = Vec::with_capacity(req.numbers.len());
    for number in req.numbers {
        let presigned = st
            .storage
            .public
            .upload_part()
            .bucket(&st.storage.bucket)
            .key(&key)
            .upload_id(&req.upload_id)
            .part_number(number)
            .presigned(PresigningConfig::expires_in(PRESIGN_TTL).map_err(s3_build_err)?)
            .await
            .map_err(s3_err)?;
        out.push(MultipartPartUrl {
            number,
            url: presigned.uri().to_string(),
        });
    }
    Ok(Json(out))
}

pub async fn multipart_complete(
    State(st): State<SharedState>,
    member: RoomMember,
    Json(mut req): Json<MultipartCompleteRequest>,
) -> ApiResult<StatusCode> {
    let key = file_key(&member.room_id, &req.path)?;
    check_upload(&st, &member, &clean_path(&req.path, false)?).await?;
    if req.parts.is_empty() {
        return Err(ApiError::BadRequest("nessuna parte caricata".into()));
    }
    req.parts.sort_by_key(|p| p.number);
    let max = st.cfg.max_file_bytes;
    if max > 0 {
        // Le dimensioni le dice S3, non il client.
        let sizes: HashMap<i32, u64> = uploaded_parts(&st, &key, &req.upload_id)
            .await?
            .into_iter()
            .map(|p| (p.number, p.size))
            .collect();
        let total: u64 = req.parts.iter().filter_map(|p| sizes.get(&p.number)).sum();
        if total > max {
            let abort = st
                .storage
                .internal
                .abort_multipart_upload()
                .bucket(&st.storage.bucket)
                .key(&key)
                .upload_id(&req.upload_id);
            if let Err(e) = abort.send().await {
                tracing::warn!("upload troppo grande non annullato: {}", s3_err(e));
            }
            return Err(too_big(max));
        }
    }
    let parts = req
        .parts
        .iter()
        .map(|p| {
            CompletedPart::builder()
                .part_number(p.number)
                .e_tag(format!("\"{}\"", trim_etag(&p.etag)))
                .build()
        })
        .collect::<Vec<_>>();
    st.storage
        .internal
        .complete_multipart_upload()
        .bucket(&st.storage.bucket)
        .key(&key)
        .upload_id(&req.upload_id)
        // Controllo definitivo di `check_free`: tra l'avvio e la fine possono passare giorni.
        .set_if_none_match(attachment(&clean_path(&req.path, false)?).then(|| "*".into()))
        .multipart_upload(
            CompletedMultipartUpload::builder()
                .set_parts(Some(parts))
                .build(),
        )
        .send()
        .await
        .map_err(s3_err)?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn multipart_abort(
    State(st): State<SharedState>,
    RoomMember { room_id, .. }: RoomMember,
    Json(req): Json<MultipartAbortRequest>,
) -> ApiResult<StatusCode> {
    let key = file_key(&room_id, &req.path)?;
    st.storage
        .internal
        .abort_multipart_upload()
        .bucket(&st.storage.bucket)
        .key(&key)
        .upload_id(&req.upload_id)
        .send()
        .await
        .map_err(s3_err)?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn download_url(
    State(st): State<SharedState>,
    RoomMember { room_id, .. }: RoomMember,
    Query(q): Query<PathQuery>,
) -> ApiResult<Json<PresignedUrl>> {
    let path = clean_path(&q.path, false)?;
    let key = format!("{}{path}", room_root(&room_id));
    let name = display_name(&path);
    let mut op = st
        .storage
        .public
        .get_object()
        .bucket(&st.storage.bucket)
        .key(key);
    op = match inline_type(&path).filter(|_| q.inline) {
        Some(ct) => op
            .response_content_disposition(disposition("inline", name))
            .response_content_type(ct),
        None => op.response_content_disposition(disposition("attachment", name)),
    };
    let (presign, expires_in) = if q.inline {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let (start, left) = inline_window(now);
        // I media in chat e in bacheca hanno nomi unici e non cambiano: il browser può
        // tenerli in cache. Il valore è fisso perché fa parte dell'URL firmato (un valore
        // che cambia a ogni secondo darebbe un URL diverso a ogni richiesta).
        op = op.response_cache_control(format!("private, max-age={INLINE_WINDOW}, immutable"));
        let cfg = PresigningConfig::builder()
            .start_time(UNIX_EPOCH + Duration::from_secs(start))
            .expires_in(Duration::from_secs(2 * INLINE_WINDOW))
            .build()
            .map_err(s3_build_err)?;
        (cfg, left)
    } else {
        (
            PresigningConfig::expires_in(PRESIGN_TTL).map_err(s3_build_err)?,
            PRESIGN_TTL.as_secs(),
        )
    };
    let presigned = op.presigned(presign).await.map_err(s3_err)?;
    Ok(Json(PresignedUrl {
        url: presigned.uri().to_string(),
        method: "GET".into(),
        expires_in,
    }))
}

pub async fn create_folder(
    State(st): State<SharedState>,
    member: RoomMember,
    Json(req): Json<CreateFolderRequest>,
) -> ApiResult<StatusCode> {
    let path = clean_path(req.path.trim_end_matches('/'), false)?;
    if path.is_empty() {
        return Err(ApiError::BadRequest("nome cartella vuoto".into()));
    }
    if in_soundboard(&path) && path != SOUNDBOARD_FOLDER {
        return Err(not_a_sound());
    }
    if member.power(&st).await? < MEMBER_POWER {
        return Err(ApiError::Forbidden);
    }
    let room_id = member.room_id;
    st.storage
        .internal
        .put_object()
        .bucket(&st.storage.bucket)
        .key(format!("{}{path}/{FOLDER_MARKER}", room_root(&room_id)))
        .body(Vec::new().into())
        .send()
        .await
        .map_err(s3_err)?;
    Ok(StatusCode::CREATED)
}

/// Cartelle degli allegati di chat e bacheca (`CHAT_FOLDER` e `POSTS_FOLDER` del client): i
/// messaggi puntano ai percorsi, quindi i file non si rinominano né si sovrascrivono.
const ATTACHMENT_FOLDERS: [&str; 2] = ["__chat", "__posts"];

/// Il percorso è una cartella di allegati o sta al suo interno.
fn attachment(path: &str) -> bool {
    let top = path.split('/').next().unwrap_or_default();
    ATTACHMENT_FOLDERS.contains(&top)
}

/// Nome con cui si scarica un file: gli allegati stanno in `__chat/{id}-{nome}`, con un id
/// di 16 cifre esadecimali che non va mostrato.
fn display_name(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    match name.split_once('-') {
        Some((id, rest))
            if attachment(path)
                && !rest.is_empty()
                && id.len() == 16
                && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) =>
        {
            rest
        }
        _ => name,
    }
}

/// `Content-Disposition` con il nome del file. RustFS rifiuta (400) i valori non ASCII: il
/// nome vero va in `filename*` (RFC 5987), in `filename` una versione per i client vecchi.
fn disposition(kind: &str, name: &str) -> String {
    let plain: String = name
        .chars()
        .filter(|c| !matches!(c, '"' | '\\') && !c.is_ascii_control())
        .map(|c| if c.is_ascii() { c } else { '_' })
        .collect();
    let encoded = urlencoding::encode(name);
    format!("{kind}; filename=\"{plain}\"; filename*=UTF-8''{encoded}")
}

/// `copy_source` di S3: `bucket/chiave` con la chiave codificata come URL (le chiavi delle
/// stanze contengono già `%`), tranne gli `/`.
fn copy_source(bucket: &str, key: &str) -> String {
    let enc: Vec<_> = key
        .split('/')
        .map(|s| urlencoding::encode(s).into_owned())
        .collect();
    format!("{bucket}/{}", enc.join("/"))
}

/// Nuovo percorso dopo una rinomina: `from` diventa `to`, controllati come in `clean_path`.
/// Una cartella resta una cartella (e un file un file).
fn rename_paths(from: &str, to: &str) -> ApiResult<(String, String)> {
    let is_dir = from.ends_with('/');
    let from = clean_path(from, true)?;
    let to = clean_path(
        &format!(
            "{}{}",
            to.trim_end_matches('/'),
            if is_dir { "/" } else { "" }
        ),
        true,
    )?;
    if from.is_empty() || to.is_empty() {
        return Err(ApiError::BadRequest("non puoi rinominare la radice".into()));
    }
    if from == to {
        return Err(ApiError::BadRequest("il nome è lo stesso".into()));
    }
    if attachment(&from) || attachment(&to) {
        return Err(ApiError::BadRequest(
            "gli allegati di chat e bacheca non si rinominano: i messaggi che li mostrano non li troverebbero più".into(),
        ));
    }
    // Un suono resta nella soundboard: fuori si perderebbe chi l'ha caricato.
    if (in_soundboard(&from) || in_soundboard(&to))
        && (sound_name(&from).is_none() || sound_name(&to).is_none())
    {
        return Err(not_a_sound());
    }
    if is_dir && to.starts_with(&from) {
        return Err(ApiError::BadRequest(
            "una cartella non può finire dentro sé stessa".into(),
        ));
    }
    let last = to
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or_default();
    if last.starts_with('.') {
        return Err(ApiError::BadRequest(
            "il nome non può iniziare con un punto".into(),
        ));
    }
    Ok((from, to))
}

/// Rinomina un file (con le sue anteprime) o una cartella con tutto il contenuto. S3 non
/// sa rinominare: prima si copia tutto, poi si cancellano gli originali. Se una copia
/// fallisce gli originali sono intatti e si può riprovare.
pub async fn rename(
    State(st): State<SharedState>,
    member: RoomMember,
    Json(req): Json<RenameRequest>,
) -> ApiResult<StatusCode> {
    let (from, to) = rename_paths(&req.from, &req.to)?;
    check_manage(&st, &member, &from).await?;
    let RoomMember { user, room_id } = member;
    tracing::info!(user = %user.user_id, room = %room_id, %from, %to, "rinomina di file");
    detached(async move {
        let owner = match sound_name(&from) {
            Some(name) => st.storage.sound_owners(&room_id, Some(name)).await?,
            None => HashMap::new(),
        };
        rename_keys(&st.storage, &room_root(&room_id), &from, &to).await?;
        move_sound_owner(&st, &room_id, &from, &to, owner).await
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Dopo la rinomina di un suono, il nome nuovo resta di chi l'ha caricato (e di nessun altro).
async fn move_sound_owner(
    st: &SharedState,
    room_id: &str,
    from: &str,
    to: &str,
    owner: HashMap<String, String>,
) -> ApiResult<()> {
    let (Some(old), Some(new)) = (sound_name(from), sound_name(to)) else {
        return Ok(());
    };
    st.storage.forget_sound_owner(room_id, new).await?;
    if let Some(user) = owner.get(old) {
        put_sound_owner(st, room_id, new, user).await?;
    }
    st.storage.forget_sound_owner(room_id, old).await
}

async fn rename_keys(storage: &Storage, root: &str, from: &str, to: &str) -> ApiResult<()> {
    // Il nome nuovo non deve esserci già (né come file né come cartella).
    let target = to.trim_end_matches('/');
    let dir_taken = storage
        .internal
        .list_objects_v2()
        .bucket(&storage.bucket)
        .prefix(format!("{root}{target}/"))
        .max_keys(1)
        .send()
        .await
        .map_err(s3_err)?
        .key_count()
        .unwrap_or(0)
        > 0;
    if dir_taken || storage.exists(&format!("{root}{target}")).await? {
        return Err(ApiError::Conflict(format!(
            "esiste già «{}»",
            target.rsplit('/').next().unwrap_or(target)
        )));
    }

    let mut moves: Vec<Move> = Vec::new();
    if from.ends_with('/') {
        let old_prefix = format!("{root}{from}");
        for old in storage.keys(&old_prefix).await? {
            if let Some(rest) = old.strip_prefix(&old_prefix) {
                let new = format!("{root}{to}{rest}");
                moves.push(Move {
                    old,
                    new,
                    optional: false,
                });
            }
        }
        if moves.is_empty() {
            return Err(ApiError::NotFound("cartella non trovata".into()));
        }
    } else {
        let thumbs = thumb_paths(from).into_iter().zip(thumb_paths(to));
        for (i, (old, new)) in std::iter::once((from.to_string(), to.to_string()))
            .chain(thumbs)
            .enumerate()
        {
            moves.push(Move {
                old: format!("{root}{old}"),
                new: format!("{root}{new}"),
                optional: i > 0,
            });
        }
    }

    let (done, error) = storage.copy_all(moves).await;
    if let Some(e) = error {
        let copies: Vec<String> = done.into_iter().map(|m| m.new).collect();
        if let Err(undo) = storage.delete_all(&copies).await {
            tracing::error!("rinomina annullata, ma restano delle copie in {root}{to}: {undo}");
        }
        return Err(match e {
            // Un file della cartella eliminato durante la copia, o il file stesso.
            ApiError::NotFound(_) => ApiError::NotFound("file non trovato: riprova".into()),
            e => e,
        });
    }
    let originals: Vec<String> = done.into_iter().map(|m| m.old).collect();
    storage.delete_all(&originals).await
}

/// Cartella delle anteprime delle immagini, accanto al file (vedi `thumb.rs` del client).
const THUMBS_DIR: &str = ".thumbs";

/// Percorsi possibili dell'anteprima di `path` (WebP, o JPEG dove WebP non c'è).
fn thumb_paths(path: &str) -> Vec<String> {
    let (dir, name) = match path.rsplit_once('/') {
        Some((d, n)) => (format!("{d}/"), n),
        None => (String::new(), path),
    };
    if dir.ends_with(&format!("{THUMBS_DIR}/")) {
        return Vec::new(); // è già un'anteprima
    }
    ["webp", "jpg"]
        .iter()
        .map(|ext| format!("{dir}{THUMBS_DIR}/{name}.{ext}"))
        .collect()
}

/// Elimina un file, oppure ricorsivamente una cartella se `path` termina con `/`.
pub async fn delete(
    State(st): State<SharedState>,
    member: RoomMember,
    Query(q): Query<PathQuery>,
) -> ApiResult<StatusCode> {
    let path = clean_path(&q.path, true)?;
    if path.is_empty() {
        return Err(ApiError::BadRequest("non puoi eliminare la radice".into()));
    }
    check_manage(&st, &member, &path).await?;
    let RoomMember { user, room_id } = member;
    tracing::info!(user = %user.user_id, room = %room_id, %path, "eliminazione di file");
    st.usage.forget(&room_id);
    let key = format!("{}{path}", room_root(&room_id));
    let s3 = &st.storage.internal;
    let bucket = &st.storage.bucket;

    if !path.ends_with('/') {
        s3.delete_object()
            .bucket(bucket)
            .key(key)
            .send()
            .await
            .map_err(s3_err)?;
        // Anteprime create dal client (`thumb.rs`): non hanno senso senza l'originale.
        // Cancellare una chiave inesistente non è un errore in S3.
        for thumb in thumb_paths(&path) {
            let key = format!("{}{thumb}", room_root(&room_id));
            if let Err(e) = s3.delete_object().bucket(bucket).key(key).send().await {
                tracing::warn!("anteprima di {path}: {}", s3_err(e));
            }
        }
        if let Some(name) = sound_name(&path) {
            st.storage.forget_sound_owner(&room_id, name).await?;
        }
        return Ok(StatusCode::NO_CONTENT);
    }

    let keys = st.storage.keys(&key).await?;
    detached(async move { st.storage.delete_all(&keys).await }).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::{
        INLINE_WINDOW, attachment, clean_path, copy_source, display_name, inline_type,
        inline_window, rename_paths, thumb_paths,
    };

    #[test]
    fn nomi_non_ascii_nel_download() {
        let d = super::disposition("inline", "perché \"no\".txt");
        assert!(d.is_ascii());
        assert_eq!(
            d,
            "inline; filename=\"perch_ no.txt\"; filename*=UTF-8''perch%C3%A9%20%22no%22.txt"
        );
    }

    #[test]
    fn tipi_apribili_nel_browser() {
        assert_eq!(inline_type("__chat/x.PNG"), Some("image/png"));
        assert_eq!(inline_type("a/clip.webm"), Some("video/webm"));
        assert_eq!(inline_type("report.pdf"), Some("application/pdf"));
        for p in [
            "x.html",
            "x.png.html",
            "x.svg",
            "x.xml",
            "x.xhtml",
            "senza",
            "a.png/senza",
        ] {
            assert_eq!(inline_type(p), None, "{p}");
        }
    }

    #[test]
    fn rinomina() {
        assert_eq!(
            rename_paths("docs/a.txt", "docs/b.txt").unwrap(),
            ("docs/a.txt".into(), "docs/b.txt".into())
        );
        assert_eq!(
            rename_paths("foto/", "immagini").unwrap(),
            ("foto/".into(), "immagini/".into())
        );
        assert!(rename_paths("a.txt", "a.txt").is_err());
        assert!(rename_paths("a.txt", "../b.txt").is_err());
        assert!(rename_paths("a.txt", ".nascosto").is_err());
        assert!(rename_paths("__chat/x.png", "y.png").is_err());
        assert!(rename_paths("x.png", "__chat/x.png").is_err());
        assert!(rename_paths("__posts/", "altro").is_err());
        assert!(rename_paths("x.png", "__posts/x.png").is_err());
        assert!(rename_paths("__chatty/a", "__chatty/b").is_ok());
        assert!(rename_paths("foto/", "foto/sotto").is_err());
        assert!(rename_paths("", "b").is_err());
    }

    #[test]
    fn nomi_degli_allegati() {
        assert_eq!(
            display_name("__chat/0123456789abcdef-foto-1.png"),
            "foto-1.png"
        );
        assert_eq!(display_name("__posts/0123456789abcdef-a"), "a");
        // Allegati vecchi e file normali restano come sono.
        assert_eq!(display_name("__chat/video-2.mp4"), "video-2.mp4");
        assert_eq!(
            display_name("docs/0123456789abcdef-a"),
            "0123456789abcdef-a"
        );
        assert!(attachment("__chat") && attachment("__posts/.thumbs/a.webp"));
        assert!(!attachment("__soundboard/a.mp3") && !attachment("a/__chat/b"));
    }

    #[test]
    fn sorgente_della_copia() {
        assert_eq!(
            copy_source("fax", "rooms/%21a%3Ax/la mia foto.png"),
            "fax/rooms/%2521a%253Ax/la%20mia%20foto.png"
        );
    }

    #[test]
    fn inline_url_stable_within_window() {
        let base = 1_700_000_000 - 1_700_000_000 % INLINE_WINDOW;
        let (s1, left1) = inline_window(base + 10);
        let (s2, left2) = inline_window(base + INLINE_WINDOW - 1);
        assert_eq!(s1, s2, "stesso inizio firma = stesso URL");
        // Valido almeno un'altra finestra intera, al massimo due.
        assert_eq!(left1, 2 * INLINE_WINDOW - 10);
        assert_eq!(left2, INLINE_WINDOW + 1);
        assert_ne!(inline_window(base + INLINE_WINDOW).0, s1);
    }

    #[test]
    fn anteprime_del_file() {
        assert_eq!(
            thumb_paths("__chat/foto.png"),
            [
                "__chat/.thumbs/foto.png.webp",
                "__chat/.thumbs/foto.png.jpg"
            ]
        );
        assert_eq!(
            thumb_paths("foto.png"),
            [".thumbs/foto.png.webp", ".thumbs/foto.png.jpg"]
        );
        assert!(thumb_paths("__chat/.thumbs/foto.png.webp").is_empty());
    }

    #[test]
    fn rejects_traversal() {
        assert!(clean_path("../x", false).is_err());
        assert!(clean_path("a/../x", false).is_err());
        assert!(clean_path("a//x", false).is_err());
        assert!(clean_path("a/", false).is_err());
    }

    #[test]
    fn accepts_normal_paths() {
        assert_eq!(clean_path("/docs/a.pdf", false).unwrap(), "docs/a.pdf");
        assert_eq!(clean_path("docs/", true).unwrap(), "docs/");
        assert_eq!(clean_path("", true).unwrap(), "");
    }
}
