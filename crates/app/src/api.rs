//! Client HTTP per il backend `fax-server` (admin, file, token chiamate).
use std::sync::{Arc, Mutex};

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

impl Api {
    pub fn new(base: &str, matrix: Client) -> Self {
        Self {
            base: base.trim_end_matches('/').to_string(),
            http: reqwest::Client::new(),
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
        for attempt in 0..2 {
            let token = self.token(attempt > 0).await?;
            let mut req = self.http.request(method.clone(), &url).bearer_auth(token);
            if let Some(b) = body {
                req = req.json(b);
            }
            let res = req.send().await?;
            if res.status() == StatusCode::UNAUTHORIZED && attempt == 0 {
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
        unreachable!()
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
        let mut req = self.http.put(&url.url).body(bytes);
        if let Some(ct) = content_type {
            req = req.header(reqwest::header::CONTENT_TYPE, ct);
        }
        req.send().await?.error_for_status()?;
        Ok(())
    }

    /// URL presigned di download. Con `inline` il browser può mostrare/riprodurre il
    /// file invece di scaricarlo (anteprime media in chat).
    pub async fn download_url(
        &self,
        room_id: &str,
        path: &str,
        inline: bool,
    ) -> anyhow::Result<String> {
        let u: PresignedUrl = self
            .get(&format!(
                "/rooms/{}/files/download-url?path={}&inline={inline}",
                enc(room_id),
                enc(path)
            ))
            .await?;
        Ok(u.url)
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
