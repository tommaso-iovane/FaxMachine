//! Cartella file di ogni stanza su storage S3-compatibile.
//! Gli oggetti stanno sotto `rooms/<room_id codificato>/<percorso>`; i client
//! caricano e scaricano direttamente da S3 tramite URL presigned, il backend
//! controlla solo che chi le chiede sia membro della stanza.
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use aws_sdk_s3::{
    Client,
    config::{Credentials, Region},
    presigning::PresigningConfig,
    types::{
        AbortIncompleteMultipartUpload, BucketLifecycleConfiguration, CompletedMultipartUpload,
        CompletedPart, CorsConfiguration, CorsRule, Delete, ExpirationStatus, LifecycleRule,
        LifecycleRuleFilter, ObjectIdentifier,
    },
};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use serde::Deserialize;
use shared::{
    CreateFolderRequest, FileEntry, FileListing, MultipartAbortRequest, MultipartCompleteRequest,
    MultipartPartUrl, MultipartPartsRequest, MultipartStartRequest, MultipartUpload, PresignedUrl,
    RenameRequest, UploadUrlRequest, UploadedPart,
};

use crate::{
    SharedState,
    auth::AuthUser,
    config::Config,
    error::{ApiError, ApiResult},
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

fn s3_err<E: std::fmt::Display>(e: E) -> ApiError {
    ApiError::Upstream(format!("s3: {e}"))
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
    user: AuthUser,
    Path(room_id): Path<String>,
    Query(q): Query<PathQuery>,
) -> ApiResult<Json<FileListing>> {
    user.require_member(&st, &room_id).await?;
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
            });
        }
    }
    entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then(a.name.cmp(&b.name)));
    Ok(Json(FileListing { prefix, entries }))
}

pub async fn upload_url(
    State(st): State<SharedState>,
    user: AuthUser,
    Path(room_id): Path<String>,
    Json(req): Json<UploadUrlRequest>,
) -> ApiResult<Json<PresignedUrl>> {
    user.require_member(&st, &room_id).await?;
    let path = clean_path(&req.path, false)?;
    if path.is_empty() {
        return Err(ApiError::BadRequest("percorso vuoto".into()));
    }
    let key = format!("{}{path}", room_root(&room_id));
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
        .presigned(PresigningConfig::expires_in(PRESIGN_TTL).map_err(s3_err)?)
        .await
        .map_err(s3_err)?;
    Ok(Json(PresignedUrl {
        url: presigned.uri().to_string(),
        method: "PUT".into(),
        expires_in: PRESIGN_TTL.as_secs(),
    }))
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

/// Avvia un upload multipart, oppure riprende quello più recente rimasto a metà sullo
/// stesso percorso restituendo le parti già caricate: il client salta quelle uguali.
pub async fn multipart_start(
    State(st): State<SharedState>,
    user: AuthUser,
    Path(room_id): Path<String>,
    Json(req): Json<MultipartStartRequest>,
) -> ApiResult<Json<MultipartUpload>> {
    user.require_member(&st, &room_id).await?;
    let key = file_key(&room_id, &req.path)?;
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
        let mut parts = Vec::new();
        let mut marker: Option<String> = None;
        loop {
            let res = s3
                .list_parts()
                .bucket(bucket)
                .key(&key)
                .upload_id(&upload_id)
                .set_part_number_marker(marker.clone())
                .send()
                .await;
            let Ok(res) = res else { break }; // upload sparito nel frattempo: si riparte
            parts.extend(res.parts().iter().filter_map(|p| {
                Some(UploadedPart {
                    number: p.part_number()?,
                    etag: trim_etag(p.e_tag()?),
                    size: p.size().unwrap_or_default().max(0) as u64,
                })
            }));
            if res.is_truncated() != Some(true) {
                return Ok(Json(MultipartUpload { upload_id, parts }));
            }
            marker = res.next_part_number_marker().map(str::to_string);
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
    user: AuthUser,
    Path(room_id): Path<String>,
    Json(req): Json<MultipartPartsRequest>,
) -> ApiResult<Json<Vec<MultipartPartUrl>>> {
    user.require_member(&st, &room_id).await?;
    let key = file_key(&room_id, &req.path)?;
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
            .presigned(PresigningConfig::expires_in(PRESIGN_TTL).map_err(s3_err)?)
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
    user: AuthUser,
    Path(room_id): Path<String>,
    Json(mut req): Json<MultipartCompleteRequest>,
) -> ApiResult<StatusCode> {
    user.require_member(&st, &room_id).await?;
    let key = file_key(&room_id, &req.path)?;
    if req.parts.is_empty() {
        return Err(ApiError::BadRequest("nessuna parte caricata".into()));
    }
    req.parts.sort_by_key(|p| p.number);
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
    user: AuthUser,
    Path(room_id): Path<String>,
    Json(req): Json<MultipartAbortRequest>,
) -> ApiResult<StatusCode> {
    user.require_member(&st, &room_id).await?;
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
    user: AuthUser,
    Path(room_id): Path<String>,
    Query(q): Query<PathQuery>,
) -> ApiResult<Json<PresignedUrl>> {
    user.require_member(&st, &room_id).await?;
    let path = clean_path(&q.path, false)?;
    let key = format!("{}{path}", room_root(&room_id));
    let filename = path.rsplit('/').next().unwrap_or("file").replace('"', "");
    let mut op = st
        .storage
        .public
        .get_object()
        .bucket(&st.storage.bucket)
        .key(key);
    op = match inline_type(&path).filter(|_| q.inline) {
        Some(ct) => op
            .response_content_disposition(format!("inline; filename=\"{filename}\""))
            .response_content_type(ct),
        None => op.response_content_disposition(format!("attachment; filename=\"{filename}\"")),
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
            .map_err(s3_err)?;
        (cfg, left)
    } else {
        (
            PresigningConfig::expires_in(PRESIGN_TTL).map_err(s3_err)?,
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
    user: AuthUser,
    Path(room_id): Path<String>,
    Json(req): Json<CreateFolderRequest>,
) -> ApiResult<StatusCode> {
    user.require_member(&st, &room_id).await?;
    let path = clean_path(req.path.trim_end_matches('/'), false)?;
    if path.is_empty() {
        return Err(ApiError::BadRequest("nome cartella vuoto".into()));
    }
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

/// Cartella dei file condivisi in chat (`CHAT_FOLDER` del client): i messaggi puntano ai
/// percorsi, quindi i suoi file non si rinominano.
const CHAT_FOLDER: &str = "__chat";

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
    let in_chat =
        |p: &str| p == format!("{CHAT_FOLDER}/") || p.starts_with(&format!("{CHAT_FOLDER}/"));
    if in_chat(&from) || in_chat(&to) {
        return Err(ApiError::BadRequest(
            "i file della chat non si rinominano: i messaggi che li mostrano non li troverebbero più".into(),
        ));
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
/// sa rinominare: si copia ogni oggetto nella nuova chiave e poi si cancella il vecchio.
pub async fn rename(
    State(st): State<SharedState>,
    user: AuthUser,
    Path(room_id): Path<String>,
    Json(req): Json<RenameRequest>,
) -> ApiResult<StatusCode> {
    user.require_member(&st, &room_id).await?;
    let (from, to) = rename_paths(&req.from, &req.to)?;
    let root = room_root(&room_id);
    let s3 = &st.storage.internal;
    let bucket = &st.storage.bucket;

    // Il nome nuovo non deve esserci già (né come file né come cartella).
    let target = to.trim_end_matches('/');
    let file_taken = s3
        .head_object()
        .bucket(bucket)
        .key(format!("{root}{target}"))
        .send()
        .await
        .is_ok();
    let dir_taken = s3
        .list_objects_v2()
        .bucket(bucket)
        .prefix(format!("{root}{target}/"))
        .max_keys(1)
        .send()
        .await
        .map_err(s3_err)?
        .key_count()
        .unwrap_or(0)
        > 0;
    let exists = file_taken || dir_taken;
    if exists {
        return Err(ApiError::BadRequest(format!(
            "esiste già «{}»",
            target.rsplit('/').next().unwrap_or(target)
        )));
    }

    // Coppie (vecchia, nuova) relative alla stanza.
    let mut moves: Vec<(String, String)> = Vec::new();
    if from.ends_with('/') {
        let mut pages = s3
            .list_objects_v2()
            .bucket(bucket)
            .prefix(format!("{root}{from}"))
            .into_paginator()
            .send();
        while let Some(page) = pages.next().await {
            let page = page.map_err(s3_err)?;
            for k in page.contents().iter().filter_map(|o| o.key()) {
                let rel = k.strip_prefix(&root).unwrap_or(k);
                if let Some(rest) = rel.strip_prefix(from.as_str()) {
                    moves.push((rel.to_string(), format!("{to}{rest}")));
                }
            }
        }
        if moves.is_empty() {
            return Err(ApiError::BadRequest("cartella non trovata".into()));
        }
    } else {
        moves.push((from.clone(), to.clone()));
        let new_thumbs = thumb_paths(&to);
        for (old, new) in thumb_paths(&from).into_iter().zip(new_thumbs) {
            moves.push((old, new));
        }
    }

    for (i, (old, new)) in moves.iter().enumerate() {
        let res = s3
            .copy_object()
            .bucket(bucket)
            .copy_source(copy_source(bucket, &format!("{root}{old}")))
            .key(format!("{root}{new}"))
            .send()
            .await;
        if let Err(e) = res {
            // Le anteprime di un file possono non esserci: solo il file conta.
            let optional = !from.ends_with('/') && i > 0;
            if optional {
                continue;
            }
            return Err(s3_err(e));
        }
        if let Err(e) = s3
            .delete_object()
            .bucket(bucket)
            .key(format!("{root}{old}"))
            .send()
            .await
        {
            tracing::warn!(
                "rinomina di {old}: copia fatta, cancellazione fallita: {}",
                s3_err(e)
            );
        }
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Elimina un file, oppure ricorsivamente una cartella se `path` termina con `/`.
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

pub async fn delete(
    State(st): State<SharedState>,
    user: AuthUser,
    Path(room_id): Path<String>,
    Query(q): Query<PathQuery>,
) -> ApiResult<StatusCode> {
    user.require_member(&st, &room_id).await?;
    let path = clean_path(&q.path, true)?;
    if path.is_empty() {
        return Err(ApiError::BadRequest("non puoi eliminare la radice".into()));
    }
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
        return Ok(StatusCode::NO_CONTENT);
    }

    let mut pages = s3
        .list_objects_v2()
        .bucket(bucket)
        .prefix(&key)
        .into_paginator()
        .send();
    while let Some(page) = pages.next().await {
        let page = page.map_err(s3_err)?;
        let ids: Vec<ObjectIdentifier> = page
            .contents()
            .iter()
            .filter_map(|o| o.key())
            .filter_map(|k| ObjectIdentifier::builder().key(k).build().ok())
            .collect();
        if ids.is_empty() {
            continue;
        }
        let del = Delete::builder()
            .set_objects(Some(ids))
            .build()
            .map_err(s3_err)?;
        s3.delete_objects()
            .bucket(bucket)
            .delete(del)
            .send()
            .await
            .map_err(s3_err)?;
    }
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::{
        INLINE_WINDOW, clean_path, copy_source, inline_type, inline_window, rename_paths,
        thumb_paths,
    };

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
        assert!(rename_paths("foto/", "foto/sotto").is_err());
        assert!(rename_paths("", "b").is_err());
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
