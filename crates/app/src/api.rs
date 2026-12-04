//! Client HTTP per il backend `fax-server` (admin, file, token chiamate).
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use matrix_sdk::{Client, ruma::api::client::account::request_openid_token};
use reqwest::{Method, StatusCode};
use serde::{Serialize, de::DeserializeOwned};
use shared::*;

use crate::matrix::Mx;

#[derive(Clone)]
pub struct Api {
    base: String,
    http: reqwest::Client,
    matrix: Client,
    session: Arc<Mutex<Option<SessionResponse>>>,
}

impl PartialEq for Api {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.session, &other.session)
    }
}

fn enc(s: &str) -> String {
    urlencoding::encode(s).into_owned()
}

/// Tempo massimo di una chiamata JSON al backend: oltre, con una rete pessima, è meglio
/// fallire e riprovare che restare appesi per sempre (su wasm non c'è un default).
const API_TIMEOUT: Duration = Duration::from_secs(30);
/// Tentativi per le richieste idempotenti (GET, PUT su S3) in caso di errore di rete.
const ATTEMPTS: u32 = 3;

/// Errore di rete (connessione caduta, timeout): ha senso riprovare.
fn transient(e: &reqwest::Error) -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    {
        e.is_connect() || e.is_timeout() || e.is_request() || e.is_body()
    }
    #[cfg(target_arch = "wasm32")]
    {
        // Su wasm fetch non distingue i casi: ogni errore senza stato HTTP è di rete.
        e.status().is_none()
    }
}

fn http_client() -> reqwest::Client {
    let b = reqwest::Client::builder();
    #[cfg(not(target_arch = "wasm32"))]
    // Niente timeout totale (gli upload grandi su linee lente durano minuti), ma una
    // connessione che non si apre o resta muta viene chiusa.
    let b = b
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(60));
    b.build().unwrap_or_default()
}

impl Api {
    pub fn new(base: &str, matrix: Client) -> Self {
        Self {
            base: base.trim_end_matches('/').to_string(),
            http: http_client(),
            matrix,
            session: Arc::new(Mutex::new(None)),
        }
    }

    /// Ottiene (o rinnova) la sessione del backend scambiando un OpenID token.
    pub async fn login(&self) -> anyhow::Result<SessionResponse> {
        let user_id = self
            .matrix
            .user_id()
            .ok_or_else(|| anyhow::anyhow!("non loggato"))?;
        let openid = self
            .matrix
            .send(request_openid_token::v3::Request::new(user_id.to_owned()))
            .await
            .mx()?;
        let res: SessionResponse = self
            .http
            .post(format!("{}/api/session", self.base))
            .timeout(API_TIMEOUT)
            .json(&SessionRequest {
                openid_token: openid.access_token,
            })
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        *self.session.lock().unwrap() = Some(res.clone());
        Ok(res)
    }

    /// MXID dell'account di servizio del backend (da invitare nelle stanze).
    pub fn service_user_id(&self) -> Option<String> {
        self.session
            .lock()
            .unwrap()
            .as_ref()
            .map(|s| s.service_user_id.clone())
    }

    pub fn is_admin(&self) -> bool {
        self.session
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|s| s.is_admin)
    }

    async fn token(&self, force: bool) -> anyhow::Result<String> {
        if !force && let Some(s) = self.session.lock().unwrap().as_ref() {
            return Ok(s.token.clone());
        }
        Ok(self.login().await?.token)
    }

    async fn send<B: Serialize>(
        &self,
        method: Method,
        path: &str,
        body: Option<&B>,
    ) -> anyhow::Result<reqwest::Response> {
        let url = format!("{}/api{path}", self.base);
        let idempotent = method == Method::GET;
        let mut renewed = false;
        let mut net_errors = 0;
        loop {
            let token = self.token(renewed).await?;
            let mut req = self
                .http
                .request(method.clone(), &url)
                .bearer_auth(token)
                .timeout(API_TIMEOUT);
            if let Some(b) = body {
                req = req.json(b);
            }
            let res = match req.send().await {
                Ok(r) => r,
                Err(e) if idempotent && transient(&e) && net_errors + 1 < ATTEMPTS => {
                    net_errors += 1;
                    matrix_sdk::sleep::sleep(Duration::from_secs(1 << net_errors)).await;
                    continue;
                }
                Err(e) => return Err(e.into()),
            };
            if res.status() == StatusCode::UNAUTHORIZED && !renewed {
                renewed = true;
                continue; // JWT scaduto: rinnova e riprova
            }
            if !res.status().is_success() {
                let status = res.status();
                let msg = res
                    .json::<serde_json::Value>()
                    .await
                    .ok()
                    .and_then(|v| v["error"].as_str().map(str::to_string))
                    .unwrap_or_else(|| status.to_string());
                anyhow::bail!(msg);
            }
            return Ok(res);
        }
    }

    async fn get<T: DeserializeOwned>(&self, path: &str) -> anyhow::Result<T> {
        Ok(self
            .send::<()>(Method::GET, path, None)
            .await?
            .json()
            .await?)
    }

    async fn post<B: Serialize, T: DeserializeOwned>(
        &self,
        path: &str,
        b: &B,
    ) -> anyhow::Result<T> {
        Ok(self.send(Method::POST, path, Some(b)).await?.json().await?)
    }

    /// Utenti del server (rubrica per i messaggi diretti).
    pub async fn directory(&self) -> anyhow::Result<Vec<UserSummary>> {
        self.get("/users").await
    }

    // ---- admin ----
    pub async fn list_users(&self) -> anyhow::Result<Vec<UserSummary>> {
        self.get("/admin/users").await
    }

    pub async fn create_user(&self, req: &CreateUserRequest) -> anyhow::Result<UserSummary> {
        self.post("/admin/users", req).await
    }

    pub async fn deactivate_user(&self, user_id: &str) -> anyhow::Result<()> {
        self.send::<()>(
            Method::POST,
            &format!("/admin/users/{}/deactivate", enc(user_id)),
            None,
        )
        .await?;
        Ok(())
    }

    // ---- file ----
    pub async fn list_files(&self, room_id: &str, prefix: &str) -> anyhow::Result<FileListing> {
        self.get(&format!(
            "/rooms/{}/files?path={}",
            enc(room_id),
            enc(prefix)
        ))
        .await
    }

    pub async fn upload_file(
        &self,
        room_id: &str,
        path: &str,
        content_type: Option<String>,
        bytes: Vec<u8>,
    ) -> anyhow::Result<()> {
        let url: PresignedUrl = self
            .post(
                &format!("/rooms/{}/files/upload-url", enc(room_id)),
                &UploadUrlRequest {
                    path: path.to_string(),
                    content_type: content_type.clone(),
                },
            )
            .await?;
        // Il PUT su un URL presigned è idempotente: se la rete cade a metà si riprova.
        let mut attempt = 1;
        loop {
            let mut req = self.http.put(&url.url).body(bytes.clone());
            if let Some(ct) = &content_type {
                req = req.header(reqwest::header::CONTENT_TYPE, ct);
            }
            match req.send().await {
                Ok(res) => {
                    res.error_for_status()?;
                    return Ok(());
                }
                Err(e) if transient(&e) && attempt < ATTEMPTS => {
                    attempt += 1;
                    matrix_sdk::sleep::sleep(Duration::from_secs(2)).await;
                }
                Err(e) => return Err(e.into()),
            }
        }
    }

    /// URL presigned di download. Con `inline` il browser può mostrare/riprodurre il
    /// file invece di scaricarlo (anteprime media in chat).
    pub async fn download_url(
        &self,
        room_id: &str,
        path: &str,
        inline: bool,
    ) -> anyhow::Result<String> {
        Ok(self.download_url_ttl(room_id, path, inline).await?.0)
    }

    /// Come `download_url`, con la validità residua dell'URL in secondi.
    pub async fn download_url_ttl(
        &self,
        room_id: &str,
        path: &str,
        inline: bool,
    ) -> anyhow::Result<(String, u64)> {
        let u: PresignedUrl = self
            .get(&format!(
                "/rooms/{}/files/download-url?path={}&inline={inline}",
                enc(room_id),
                enc(path)
            ))
            .await?;
        Ok((u.url, u.expires_in))
    }

    pub async fn create_folder(&self, room_id: &str, path: &str) -> anyhow::Result<()> {
        self.send(
            Method::POST,
            &format!("/rooms/{}/folders", enc(room_id)),
            Some(&CreateFolderRequest {
                path: path.to_string(),
            }),
        )
        .await?;
        Ok(())
    }

    pub async fn delete_path(&self, room_id: &str, path: &str) -> anyhow::Result<()> {
        self.send::<()>(
            Method::DELETE,
            &format!("/rooms/{}/files?path={}", enc(room_id), enc(path)),
            None,
        )
        .await?;
        Ok(())
    }

    // ---- chiamate ----
    pub async fn call_token(&self, room_id: &str) -> anyhow::Result<CallToken> {
        self.post(&format!("/rooms/{}/call-token", enc(room_id)), &())
            .await
    }

    /// MXID di chi è collegato ora alla chiamata della stanza.
    pub async fn call_participants(&self, room_id: &str) -> anyhow::Result<Vec<String>> {
        let p: CallParticipants = self
            .get(&format!("/rooms/{}/call-participants", enc(room_id)))
            .await?;
        Ok(p.users)
    }
}
