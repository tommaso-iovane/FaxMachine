//! Cartella file di ogni stanza su storage S3-compatibile.
//! Gli oggetti stanno sotto `rooms/<room_id codificato>/<percorso>`; i client
//! caricano e scaricano direttamente da S3 tramite URL presigned, il backend
//! controlla solo che chi le chiede sia membro della stanza.
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use aws_sdk_s3::{
    Client,
    config::{Credentials, Region},
    presigning::PresigningConfig,
    types::{CorsConfiguration, CorsRule, Delete, ObjectIdentifier},
};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use serde::Deserialize;
use shared::{CreateFolderRequest, FileEntry, FileListing, PresignedUrl, UploadUrlRequest};

use crate::{
    SharedState,
    auth::AuthUser,
    config::Config,
    error::{ApiError, ApiResult},
};

const PRESIGN_TTL: Duration = Duration::from_secs(15 * 60);
/// Finestra degli URL inline (anteprime media in chat e bacheca). Dentro la stessa
/// finestra lo stesso file ha sempre lo stesso URL, quindi il browser lo prende dalla
/// cache invece di riscaricarlo a ogni cambio stanza. Ogni URL vale da 1 a 2 finestre.
const INLINE_WINDOW: u64 = 60 * 60;

/// Inizio della finestra corrente e validità residua (s) di un URL inline firmato ora.
fn inline_window(now_secs: u64) -> (u64, u64) {
    let start = now_secs - now_secs % INLINE_WINDOW;
    (start, start + 2 * INLINE_WINDOW - now_secs)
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
        .key(key)
        .response_content_disposition(format!(
            "{}; filename=\"{filename}\"",
            if q.inline { "inline" } else { "attachment" }
        ));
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

/// Elimina un file, oppure ricorsivamente una cartella se `path` termina con `/`.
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
    use super::{INLINE_WINDOW, clean_path, inline_window};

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
