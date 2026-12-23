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
/// I comandi AI sono lenti: il backend si ferma da sé dopo 50 s.
const AI_TIMEOUT: Duration = Duration::from_secs(58);
/// Tentativi per le richieste idempotenti (GET, PUT su S3) in caso di errore di rete.
const ATTEMPTS: u32 = 3;

/// Oltre questa dimensione i file si caricano a parti (upload multipart riprendibile).
pub const MULTIPART_THRESHOLD: usize = 16 << 20;
/// Dimensione di una parte (S3 vuole almeno 5 MiB, tranne l'ultima).
const PART_SIZE: usize = 8 << 20;
/// URL di parti chiesti per volta.
const PART_URL_BATCH: usize = 4;

/// MD5 esadecimale: l'ETag che S3 dà a una parte di un upload multipart.
pub(crate) fn md5_hex(data: &[u8]) -> String {
    use md5::Digest;
    md5::Md5::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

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

/// Esito fallito di un PUT: si riprova solo per gli errori di rete.
enum PutError {
    Transient(anyhow::Error),
    Fatal(anyhow::Error),
}

pub(crate) fn http_client() -> reqwest::Client {
    let b = reqwest::Client::builder();
    // Android: CA di sistema lette dai file, senza il verificatore di piattaforma (vedi tls.rs).
    #[cfg(target_os = "android")]
    let b = b.tls_certs_only(crate::tls::roots());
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

    /// Il server ha le GIF (chiave KLIPY configurata).
    pub fn gifs_enabled(&self) -> bool {
        self.session
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|s| s.gifs)
    }

    /// Il server ha i comandi AI (token di Puter configurato).
    pub fn ai_enabled(&self) -> bool {
        self.session.lock().unwrap().as_ref().is_some_and(|s| s.ai)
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
        self.send_within(API_TIMEOUT, method, path, body).await
    }

    async fn send_within<B: Serialize>(
        &self,
        timeout: Duration,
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
                .timeout(timeout);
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

    /// Nuova password per un utente; con `logout` chiude anche le sue sessioni.
    pub async fn reset_password(
        &self,
        user_id: &str,
        password: &str,
        logout: bool,
    ) -> anyhow::Result<()> {
        let body = ResetPasswordRequest {
            password: password.to_string(),
            logout,
        };
        self.send(
            Method::POST,
            &format!("/admin/users/{}/password", enc(user_id)),
            Some(&body),
        )
        .await?;
        Ok(())
    }

    /// Concede o revoca il ruolo di amministratore.
    pub async fn set_admin(&self, user_id: &str, admin: bool) -> anyhow::Result<()> {
        self.send(
            Method::POST,
            &format!("/admin/users/{}/admin", enc(user_id)),
            Some(&SetAdminRequest { admin }),
        )
        .await?;
        Ok(())
    }

    // ---- anteprime e GIF ----

    /// Anteprima Open Graph di una pagina web (`None` se la pagina non ne ha).
    pub async fn link_preview(&self, url: &str) -> anyhow::Result<Option<LinkPreview>> {
        self.get(&format!("/link-preview?url={}", enc(url))).await
    }

    /// GIF di tendenza (`query` vuota) o risultati di una ricerca su KLIPY; `page` parte da 1.
    pub async fn gifs(&self, query: &str, page: u32) -> anyhow::Result<GifPage> {
        self.get(&format!("/gifs?q={}&page={page}", enc(query)))
            .await
    }

    // ---- AI ----

    async fn ai(&self, path: &str, prompt: &str) -> anyhow::Result<reqwest::Response> {
        let req = AiRequest {
            prompt: prompt.to_string(),
        };
        self.send_within(AI_TIMEOUT, Method::POST, path, Some(&req))
            .await
    }

    /// Genera un'immagine dalla descrizione: tipo MIME e contenuto.
    pub async fn generate_image(&self, prompt: &str) -> anyhow::Result<(String, Vec<u8>)> {
        let res = self.ai("/ai/image", prompt).await?;
        let content_type = res
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("image/png")
            .to_string();
        Ok((content_type, res.bytes().await?.to_vec()))
    }

    /// Risposta dell'AI a una domanda (markdown).
    pub async fn ask(&self, prompt: &str) -> anyhow::Result<String> {
        let res: AiAnswer = self.ai("/ai/ask", prompt).await?.json().await?;
        Ok(res.text)
    }

    /// Testo letto ad alta voce (MP3).
    pub async fn speech(&self, text: &str) -> anyhow::Result<Vec<u8>> {
        Ok(self.ai("/ai/speech", text).await?.bytes().await?.to_vec())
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
        self.upload_file_progress(room_id, path, content_type, bytes, &|_, _| {})
            .await
    }

    /// Carica un file nella cartella della stanza. Oltre `MULTIPART_THRESHOLD` usa un
    /// upload multipart a parti da `PART_SIZE`: se la rete cade, un nuovo tentativo sullo
    /// stesso percorso riprende dalle parti già presenti su S3. `progress(caricati, totale)`
    /// si chiama dopo ogni parte.
    pub async fn upload_file_progress(
        &self,
        room_id: &str,
        path: &str,
        content_type: Option<String>,
        bytes: Vec<u8>,
        progress: &dyn Fn(u64, u64),
    ) -> anyhow::Result<()> {
        let total = bytes.len() as u64;
        if bytes.len() > MULTIPART_THRESHOLD {
            return self
                .upload_multipart(room_id, path, content_type, &bytes, progress)
                .await;
        }
        let url: PresignedUrl = self
            .post(
                &format!("/rooms/{}/files/upload-url", enc(room_id)),
                &UploadUrlRequest {
                    path: path.to_string(),
                    content_type: content_type.clone(),
                },
            )
            .await?;
        self.put_retry(&url.url, &bytes, content_type.as_deref(), &|n| {
            progress(n.min(total), total)
        })
        .await?;
        progress(total, total);
        Ok(())
    }

    /// PUT su un URL presigned, ripetuto se la rete cade (è idempotente). Restituisce
    /// l'ETag della risposta, senza virgolette. `on_sent` riceve i byte già inviati.
    async fn put_retry(
        &self,
        url: &str,
        body: &[u8],
        content_type: Option<&str>,
        on_sent: &dyn Fn(u64),
    ) -> anyhow::Result<Option<String>> {
        let mut attempt = 1;
        loop {
            match self.put_progress(url, body, content_type, on_sent).await {
                Ok(etag) => return Ok(etag),
                Err(PutError::Transient(_)) if attempt < ATTEMPTS => {
                    attempt += 1;
                    on_sent(0);
                    matrix_sdk::sleep::sleep(Duration::from_secs(2 << attempt)).await;
                }
                Err(PutError::Transient(e) | PutError::Fatal(e)) => return Err(e),
            }
        }
    }

    /// Un PUT con l'avanzamento: il corpo passa a pezzi da 64 KiB e un contatore dice
    /// quanti ne ha presi la connessione; lo si legge ogni 200 ms.
    #[cfg(not(target_arch = "wasm32"))]
    async fn put_progress(
        &self,
        url: &str,
        body: &[u8],
        content_type: Option<&str>,
        on_sent: &dyn Fn(u64),
    ) -> Result<Option<String>, PutError> {
        use std::sync::atomic::{AtomicU64, Ordering};

        use futures::future::{Either, select};

        let counter = Arc::new(AtomicU64::new(0));
        let c = counter.clone();
        let chunks: Vec<Vec<u8>> = body.chunks(64 << 10).map(<[u8]>::to_vec).collect();
        let stream = futures::stream::iter(chunks.into_iter().map(move |ch| {
            c.fetch_add(ch.len() as u64, Ordering::Relaxed);
            Ok::<_, std::io::Error>(ch)
        }));
        // S3 vuole la lunghezza (niente `chunked`): con l'intestazione esplicita hyper la usa.
        let mut req = self
            .http
            .put(url)
            .header(reqwest::header::CONTENT_LENGTH, body.len())
            .body(reqwest::Body::wrap_stream(stream));
        if let Some(ct) = content_type {
            req = req.header(reqwest::header::CONTENT_TYPE, ct);
        }
        let send = req.send();
        futures::pin_mut!(send);
        let res = loop {
            let tick = matrix_sdk::sleep::sleep(Duration::from_millis(200));
            futures::pin_mut!(tick);
            match select(send.as_mut(), tick).await {
                Either::Left((res, _)) => break res,
                Either::Right(_) => on_sent(counter.load(Ordering::Relaxed)),
            }
        };
        let res = res.map_err(|e| {
            if transient(&e) {
                PutError::Transient(e.into())
            } else {
                PutError::Fatal(e.into())
            }
        })?;
        let res = res
            .error_for_status()
            .map_err(|e| PutError::Fatal(e.into()))?;
        on_sent(body.len() as u64);
        Ok(res
            .headers()
            .get(reqwest::header::ETAG)
            .and_then(|v| v.to_str().ok())
            .map(|v| v.trim_matches('"').to_string()))
    }

    /// Sul web `fetch` non dà l'avanzamento dell'invio: si usa `XMLHttpRequest`, che scrive
    /// i byte inviati in un oggetto letto ogni 200 ms.
    #[cfg(target_arch = "wasm32")]
    async fn put_progress(
        &self,
        url: &str,
        body: &[u8],
        content_type: Option<&str>,
        on_sent: &dyn Fn(u64),
    ) -> Result<Option<String>, PutError> {
        use futures::future::{Either, select};
        use js_sys::{Array, Function, Object, Promise, Reflect, Uint8Array};

        let put = Function::new_with_args(
            "url, body, ct, state",
            r#"return new Promise((resolve, reject) => {
  const x = new XMLHttpRequest();
  x.open("PUT", url);
  if (ct) x.setRequestHeader("Content-Type", ct);
  x.upload.onprogress = (e) => { state.loaded = e.loaded; };
  x.onload = () => {
    if (x.status >= 200 && x.status < 300) resolve(x.getResponseHeader("ETag") || "");
    else reject("HTTP " + x.status);
  };
  x.onerror = () => reject("network");
  x.ontimeout = () => reject("network");
  x.send(body);
});"#,
        );
        let state = Object::new();
        let args = Array::new();
        args.push(&url.into());
        args.push(&Uint8Array::from(body).into());
        args.push(&content_type.unwrap_or_default().into());
        args.push(&state);
        let promise: Promise = put
            .apply(&wasm_bindgen::JsValue::NULL, &args)
            .map_err(|e| PutError::Fatal(anyhow::anyhow!("{e:?}")))?
            .into();
        let done = wasm_bindgen_futures::JsFuture::from(promise);
        futures::pin_mut!(done);
        let res = loop {
            let tick = matrix_sdk::sleep::sleep(Duration::from_millis(200));
            futures::pin_mut!(tick);
            match select(done.as_mut(), tick).await {
                Either::Left((res, _)) => break res,
                Either::Right(_) => {
                    if let Some(n) = Reflect::get(&state, &"loaded".into())
                        .ok()
                        .and_then(|v| v.as_f64())
                    {
                        on_sent(n as u64);
                    }
                }
            }
        };
        match res {
            Ok(etag) => {
                on_sent(body.len() as u64);
                Ok(etag
                    .as_string()
                    .filter(|e| !e.is_empty())
                    .map(|e| e.trim_matches('"').to_string()))
            }
            Err(e) => {
                let msg = e.as_string().unwrap_or_else(|| format!("{e:?}"));
                if msg == "network" {
                    Err(PutError::Transient(anyhow::anyhow!("errore di rete")))
                } else {
                    Err(PutError::Fatal(anyhow::anyhow!("upload fallito: {msg}")))
                }
            }
        }
    }

    async fn upload_multipart(
        &self,
        room_id: &str,
        path: &str,
        content_type: Option<String>,
        bytes: &[u8],
        progress: &dyn Fn(u64, u64),
    ) -> anyhow::Result<()> {
        let base = format!("/rooms/{}/files/multipart", enc(room_id));
        let total = bytes.len() as u64;
        let up: MultipartUpload = self
            .post(
                &base,
                &MultipartStartRequest {
                    path: path.to_string(),
                    content_type,
                },
            )
            .await?;
        let chunks: Vec<&[u8]> = bytes.chunks(PART_SIZE).collect();
        // Parti già su S3 (upload ripreso): si tengono solo se identiche a quelle locali.
        let mut done: Vec<UploadedPart> = Vec::new();
        let mut todo: Vec<i32> = Vec::new();
        for (i, chunk) in chunks.iter().enumerate() {
            let number = i as i32 + 1;
            match up.parts.iter().find(|p| p.number == number) {
                Some(p) if p.size == chunk.len() as u64 && p.etag == md5_hex(chunk) => {
                    done.push(p.clone())
                }
                _ => todo.push(number),
            }
        }
        let sent = |done: &[UploadedPart]| done.iter().map(|p| p.size).sum::<u64>();
        if !done.is_empty() {
            tracing::info!(
                "upload di {path} ripreso: {} parti già caricate",
                done.len()
            );
        }
        progress(sent(&done), total);

        // Gli URL si chiedono a gruppi, poco prima di usarli: valgono 15 minuti.
        for batch in todo.chunks(PART_URL_BATCH) {
            let urls: Vec<MultipartPartUrl> = self
                .post(
                    &format!("{base}/part-urls"),
                    &MultipartPartsRequest {
                        path: path.to_string(),
                        upload_id: up.upload_id.clone(),
                        numbers: batch.to_vec(),
                    },
                )
                .await?;
            for u in urls {
                let chunk = chunks[(u.number - 1) as usize];
                let before = sent(&done);
                let on_part = |n: u64| progress((before + n).min(total), total);
                let etag = match self.put_retry(&u.url, chunk, None, &on_part).await? {
                    Some(e) => e,
                    // Senza ETag esposto (CORS dello storage) si usa l'MD5, che per una
                    // parte non cifrata coincide.
                    None => md5_hex(chunk),
                };
                done.push(UploadedPart {
                    number: u.number,
                    etag,
                    size: chunk.len() as u64,
                });
                progress(sent(&done), total);
            }
        }

        self.send(
            Method::POST,
            &format!("{base}/complete"),
            Some(&MultipartCompleteRequest {
                path: path.to_string(),
                upload_id: up.upload_id.clone(),
                parts: done,
            }),
        )
        .await?;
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

    /// Rinomina (o sposta) un file, o una cartella se `from` finisce con `/`.
    pub async fn rename_path(&self, room_id: &str, from: &str, to: &str) -> anyhow::Result<()> {
        self.send(
            Method::POST,
            &format!("/rooms/{}/files/rename", enc(room_id)),
            Some(&shared::RenameRequest {
                from: from.to_string(),
                to: to.to_string(),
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

    /// Crea un link d'invito alla stanza valido `ttl` secondi.
    pub async fn create_invite(&self, room_id: &str, ttl: u64) -> anyhow::Result<InviteLink> {
        self.post(
            &format!("/rooms/{}/invites", enc(room_id)),
            &CreateInviteRequest { ttl },
        )
        .await
    }

    /// Crea un canale della stanza (solo moderatori): restituisce l'id della stanza Matrix
    /// del canale, ancora da collegare alla stanza con `m.space.child`.
    pub async fn create_channel(&self, room_id: &str, name: &str) -> anyhow::Result<String> {
        let r: shared::ChannelCreated = self
            .post(
                &format!("/rooms/{}/channels", enc(room_id)),
                &shared::CreateChannelRequest {
                    name: name.to_string(),
                },
            )
            .await?;
        Ok(r.room_id)
    }

    /// Anteprima di un link d'invito.
    pub async fn invite_info(&self, token: &str) -> anyhow::Result<InviteInfo> {
        self.get(&format!("/invites/{}", enc(token))).await
    }

    /// Accetta un link d'invito: il bot invita l'utente, che poi entra nella stanza.
    pub async fn accept_invite(&self, token: &str) -> anyhow::Result<String> {
        let r: InviteAccepted = self
            .post(&format!("/invites/{}/accept", enc(token)), &())
            .await?;
        Ok(r.room_id)
    }

    /// Spegne per tutti il microfono di un partecipante (solo moderatori).
    pub async fn mute_in_call(&self, room_id: &str, identity: &str) -> anyhow::Result<()> {
        self.send(
            Method::POST,
            &format!("/rooms/{}/call/mute", enc(room_id)),
            Some(&MuteParticipantRequest {
                identity: identity.to_string(),
            }),
        )
        .await?;
        Ok(())
    }

    /// MXID di chi è collegato ora alla chiamata della stanza.
    pub async fn call_participants(&self, room_id: &str) -> anyhow::Result<Vec<String>> {
        let p: CallParticipants = self
            .get(&format!("/rooms/{}/call-participants", enc(room_id)))
            .await?;
        Ok(p.users)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn md5_come_etag_s3() {
        assert_eq!(super::md5_hex(b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(super::md5_hex(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
    }
}
