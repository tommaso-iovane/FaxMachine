//! Integrazione con Continuwuity.
//!
//! Continuwuity non espone un'API HTTP di amministrazione: la gestione utenti
//! avviene inviando comandi `!admin ...` nella admin room. Il backend usa un
//! account di servizio ("bot"), amministratore del server, che:
//! - esegue i comandi admin e legge la risposta del server;
//! - entra nelle stanze dell'app (su invito) per poter verificare i membri;
//! - valida gli OpenID token dei client.
use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use serde::Deserialize;
use serde_json::{Value, json};
use shared::UserSummary;
use tokio::{
    sync::{Mutex, RwLock},
    task::JoinSet,
    time::timeout,
};

use crate::{
    admin_reply,
    config::Config,
    error::{ApiError, ApiResult},
};

/// Validità della rubrica in memoria.
const USERS_TTL: Duration = Duration::from_secs(60);
/// Validità dei membri di una stanza in memoria: le uscite li invalidano subito (`sync.rs`),
/// questo è il ritardo massimo se la sync è ferma.
const MEMBERS_TTL: Duration = Duration::from_secs(5);
/// Massimo di stanze con i membri in memoria.
const MEMBERS_MAX: usize = 500;
/// Profili letti insieme per la rubrica.
const PROFILES_PARALLEL: usize = 8;
const PROFILE_TIMEOUT: Duration = Duration::from_secs(5);
/// Tempi di un comando admin: attesa del turno, invio e risposta. In tutto meno dei 30 s
/// dopo cui il client rinuncia.
const ADMIN_QUEUE: Duration = Duration::from_secs(10);
const ADMIN_SEND: Duration = Duration::from_secs(5);
const ADMIN_REPLY: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 10 });

type Members = Arc<HashSet<String>>;
/// Il lock di una stanza resta preso durante la lettura: chi arriva insieme la condivide.
type MembersSlot = Arc<Mutex<Option<(Instant, Members)>>>;

pub struct Homeserver {
    http: reqwest::Client,
    base: String,
    pub server_name: String,
    bot_localpart: String,
    bot_password: String,
    admin_room_alias: String,
    token: RwLock<Option<String>>,
    pub bot_user_id: String,
    admin_room_id: RwLock<Option<String>>,
    /// Serializza i comandi admin per poter associare le risposte.
    admin_lock: Mutex<()>,
    /// Ultima sync riuscita del bot (secondi Unix, 0 = mai).
    last_sync: AtomicU64,
    /// Rubrica. Anche qui il lock resta preso durante l'aggiornamento, di proposito.
    users_cache: Mutex<Option<(Instant, Vec<UserSummary>)>>,
    members_cache: std::sync::Mutex<HashMap<String, MembersSlot>>,
}

pub(crate) fn enc(s: &str) -> String {
    urlencoding::encode(s).into_owned()
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn txn_id() -> String {
    format!(
        "fax{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    )
}

impl Homeserver {
    pub fn new(cfg: &Config) -> Self {
        Self {
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(60))
                .build()
                .unwrap(),
            base: cfg.homeserver_url.clone(),
            server_name: cfg.server_name.clone(),
            bot_localpart: cfg.bot_user.clone(),
            bot_password: cfg.bot_password.clone(),
            admin_room_alias: cfg.admin_room_alias.clone(),
            token: RwLock::new(None),
            bot_user_id: format!("@{}:{}", cfg.bot_user, cfg.server_name),
            admin_room_id: RwLock::new(None),
            admin_lock: Mutex::new(()),
            last_sync: AtomicU64::new(0),
            users_cache: Mutex::new(None),
            members_cache: Default::default(),
        }
    }

    pub fn user_id(&self, localpart: &str) -> String {
        format!("@{localpart}:{}", self.server_name)
    }

    pub(crate) fn is_local(&self, user_id: &str) -> bool {
        user_id
            .rsplit_once(':')
            .is_some_and(|(_, s)| s == self.server_name)
    }

    // ---------------- sessione bot ----------------

    async fn password_login(&self, user: &str, password: &str) -> ApiResult<String> {
        let res = self
            .http
            .post(format!("{}/_matrix/client/v3/login", self.base))
            .json(&json!({
                "type": "m.login.password",
                "identifier": { "type": "m.id.user", "user": user },
                "password": password,
                "initial_device_display_name": "fax-server",
            }))
            .send()
            .await?;
        if !res.status().is_success() {
            return Err(ApiError::Upstream(format!(
                "login {user}: {}",
                res.text().await.unwrap_or_default()
            )));
        }
        let v: Value = res.json().await?;
        v["access_token"]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| ApiError::Upstream("login senza access_token".into()))
    }

    pub async fn bot_login(&self) -> ApiResult<()> {
        let t = self
            .password_login(&self.bot_localpart, &self.bot_password)
            .await?;
        *self.token.write().await = Some(t);
        Ok(())
    }

    async fn bot_token(&self) -> ApiResult<String> {
        if let Some(t) = self.token.read().await.clone() {
            return Ok(t);
        }
        self.bot_login().await?;
        Ok(self.token.read().await.clone().unwrap_or_default())
    }

    /// Richiesta client-server autenticata come bot, con re-login su 401.
    async fn bot_request(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<&Value>,
    ) -> ApiResult<reqwest::Response> {
        for attempt in 0..2 {
            let mut req = self
                .http
                .request(method.clone(), format!("{}{path}", self.base))
                .bearer_auth(self.bot_token().await?);
            if let Some(b) = body {
                req = req.json(b);
            }
            let res = req.send().await?;
            if res.status() == reqwest::StatusCode::UNAUTHORIZED && attempt == 0 {
                *self.token.write().await = None;
                continue;
            }
            return Ok(res);
        }
        unreachable!()
    }

    pub(crate) async fn bot_json(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<&Value>,
    ) -> ApiResult<Value> {
        let res = self.bot_request(method, path, body).await?;
        let status = res.status();
        if !status.is_success() {
            return Err(ApiError::Upstream(format!(
                "{path}: {status} {}",
                res.text().await.unwrap_or_default()
            )));
        }
        Ok(res.json().await?)
    }

    pub(crate) fn mark_synced(&self) {
        self.last_sync.store(now_secs(), Ordering::Relaxed);
    }

    /// Secondi dall'ultima sync riuscita del bot; `None` se non ce n'è ancora stata una.
    pub fn sync_age(&self) -> Option<u64> {
        match self.last_sync.load(Ordering::Relaxed) {
            0 => None,
            t => Some(now_secs().saturating_sub(t)),
        }
    }

    // ---------------- identità ----------------

    /// Valida un OpenID token emesso dall'homeserver e restituisce l'MXID.
    pub async fn openid_userinfo(&self, token: &str) -> ApiResult<String> {
        #[derive(Deserialize)]
        struct UserInfo {
            sub: String,
        }
        let res = self
            .http
            .get(format!(
                "{}/_matrix/federation/v1/openid/userinfo",
                self.base
            ))
            .query(&[("access_token", token)])
            .send()
            .await?;
        if !res.status().is_success() {
            return Err(ApiError::Unauthorized);
        }
        let info: UserInfo = res.json().await?;
        if !self.is_local(&info.sub) {
            return Err(ApiError::Forbidden);
        }
        Ok(info.sub)
    }

    // ---------------- membri ----------------

    pub(crate) async fn joined_members(&self, room_id: &str) -> ApiResult<Option<HashSet<String>>> {
        let res = self
            .bot_request(
                reqwest::Method::GET,
                &format!("/_matrix/client/v3/rooms/{}/joined_members", enc(room_id)),
                None,
            )
            .await?;
        if res.status() == reqwest::StatusCode::FORBIDDEN
            || res.status() == reqwest::StatusCode::NOT_FOUND
        {
            return Ok(None); // il bot non è nella stanza
        }
        if !res.status().is_success() {
            return Err(ApiError::Upstream(format!(
                "joined_members: {}",
                res.status()
            )));
        }
        let v: Value = res.json().await?;
        Ok(Some(
            v["joined"]
                .as_object()
                .map(|m| m.keys().cloned().collect())
                .unwrap_or_default(),
        ))
    }

    /// L'utente è nella stanza ora (`false` anche se il bot non può vederla).
    pub(crate) async fn is_joined(&self, room_id: &str, user_id: &str) -> ApiResult<bool> {
        Ok(self
            .joined_members(room_id)
            .await?
            .is_some_and(|m| m.contains(user_id)))
    }

    fn bot_missing(&self) -> ApiError {
        ApiError::BadRequest(format!(
            "il servizio {} non è membro della stanza: invitalo per abilitare file e chiamate",
            self.bot_user_id
        ))
    }

    fn members_slot(&self, room_id: &str) -> MembersSlot {
        let mut cache = self.members_cache.lock().unwrap();
        if cache.len() >= MEMBERS_MAX && !cache.contains_key(room_id) {
            // Si tengono solo le voci ancora valide (o in lettura).
            cache.retain(|_, slot| {
                slot.try_lock().map_or(true, |s| {
                    s.as_ref().is_some_and(|(t, _)| t.elapsed() < MEMBERS_TTL)
                })
            });
            if cache.len() >= MEMBERS_MAX {
                cache.clear();
            }
        }
        cache.entry(room_id.to_string()).or_default().clone()
    }

    /// I membri della stanza sono cambiati: la prossima verifica li rilegge.
    pub(crate) fn forget_members(&self, room_id: &str) {
        // Si toglie la voce intera: una lettura in corso, forse già vecchia, finisce in uno
        // slot che nessuno guarderà più.
        self.members_cache.lock().unwrap().remove(room_id);
    }

    /// Membri della stanza, con `ok` a dire se quelli in memoria bastano; errore se il bot
    /// non è nella stanza. Errori e stanze senza bot non restano in memoria.
    async fn cached_members(
        &self,
        room_id: &str,
        ok: impl Fn(&HashSet<String>) -> bool,
    ) -> ApiResult<Members> {
        let slot = self.members_slot(room_id);
        let mut slot = slot.lock().await;
        if let Some((at, members)) = slot.as_ref()
            && at.elapsed() < MEMBERS_TTL
            && ok(members)
        {
            return Ok(members.clone());
        }
        *slot = None;
        let at = Instant::now();
        let members = Arc::new(
            self.joined_members(room_id)
                .await?
                .ok_or_else(|| self.bot_missing())?,
        );
        *slot = Some((at, members.clone()));
        Ok(members)
    }

    /// Membri della stanza, al massimo di qualche secondo fa.
    pub async fn room_members(&self, room_id: &str) -> ApiResult<Members> {
        self.cached_members(room_id, |_| true).await
    }

    /// `Ok(true)` se l'utente è membro; errore esplicito se il bot non è nella stanza. Un
    /// «no» si dà solo dopo una lettura: chi è appena entrato non deve essere respinto.
    pub async fn is_room_member(&self, room_id: &str, user_id: &str) -> ApiResult<bool> {
        let members = self
            .cached_members(room_id, |m| m.contains(user_id))
            .await?;
        Ok(members.contains(user_id))
    }

    /// Permessi della stanza: evento di creazione e livelli di potere.
    pub async fn room_power(&self, room_id: &str) -> ApiResult<RoomPower> {
        // Evento completo, non solo il contenuto: serve anche il mittente (il creatore).
        let create = state_path(room_id, "m.room.create", "") + "?format=event";
        let levels = state_path(room_id, "m.room.power_levels", "");
        let (create, levels) = tokio::try_join!(
            self.bot_json(reqwest::Method::GET, &create, None),
            self.bot_json(reqwest::Method::GET, &levels, None),
        )?;
        Ok(RoomPower { create, levels })
    }

    /// Contenuto (o evento, con `?format=event` nel percorso) di uno stato della stanza;
    /// `None` se non c'è. Ogni altro errore si propaga.
    pub(crate) async fn state_opt(&self, path: &str) -> ApiResult<Option<Value>> {
        let res = self.bot_request(reqwest::Method::GET, path, None).await?;
        let status = res.status();
        if status == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !status.is_success() {
            return Err(ApiError::Upstream(format!(
                "{path}: {status} {}",
                res.text().await.unwrap_or_default()
            )));
        }
        Ok(Some(res.json().await?))
    }

    /// Istante (ms) in cui l'utente è stato espulso dalla stanza, se è fuori per decisione
    /// di altri (espulsione, ban o invito ritirato) e non sua.
    pub async fn removed_at(&self, room_id: &str, user_id: &str) -> ApiResult<Option<u64>> {
        let path = state_path(room_id, "m.room.member", user_id) + "?format=event";
        Ok(self
            .state_opt(&path)
            .await?
            .and_then(|ev| removal_ts(&ev, user_id)))
    }

    /// Nome della stanza (`m.room.name`), se il bot lo può leggere.
    pub async fn room_name(&self, room_id: &str) -> Option<String> {
        let v = self
            .bot_json(
                reqwest::Method::GET,
                &format!(
                    "/_matrix/client/v3/rooms/{}/state/m.room.name/",
                    enc(room_id)
                ),
                None,
            )
            .await
            .ok()?;
        v["name"]
            .as_str()
            .map(str::to_string)
            .filter(|n| !n.trim().is_empty())
    }

    /// Il bot invita l'utente nella stanza. Un invito già presente non è un errore.
    pub async fn invite(&self, room_id: &str, user_id: &str) -> ApiResult<()> {
        let res = self
            .bot_request(
                reqwest::Method::POST,
                &format!("/_matrix/client/v3/rooms/{}/invite", enc(room_id)),
                Some(&json!({ "user_id": user_id })),
            )
            .await?;
        if res.status().is_success() {
            return Ok(());
        }
        let status = res.status();
        let body = res.text().await.unwrap_or_default();
        if body.contains("already invited") || body.contains("already in the room") {
            return Ok(());
        }
        if status == reqwest::StatusCode::FORBIDDEN {
            return Err(ApiError::BadRequest(format!(
                "il servizio {} non può invitare in questa stanza: {body}",
                self.bot_user_id
            )));
        }
        Err(ApiError::Upstream(format!("invite: {status} {body}")))
    }

    // ---------------- canali ----------------

    /// Crea un canale della stanza `parent`: una stanza Matrix creata dal bot, figlia di
    /// `parent` (`m.space.parent`), in cui entra liberamente chi è membro di `parent`
    /// (join rule `restricted`). I membri attuali vengono invitati; ruoli, regole degli
    /// ospiti e cifratura si copiano da `parent`. Il creatore è il bot, così chi crea il
    /// canale non diventa un proprietario intoccabile (stanze v12). Il collegamento
    /// `m.space.child` nella stanza lo aggiunge il client: il bot non ha i permessi.
    pub async fn create_channel(&self, parent: &str, name: &str) -> ApiResult<String> {
        let encryption = state_path(parent, "m.room.encryption", "");
        let (power, encryption, members, version) = tokio::try_join!(
            self.room_power(parent),
            // Solo un 404 vuol dire «non cifrata»: con ogni altro errore il canale non nasce,
            // altrimenti una stanza cifrata avrebbe un canale in chiaro.
            self.state_opt(&encryption),
            self.joined_members(parent),
            self.default_room_version(),
        )?;
        let mut initial = vec![
            json!({ "type": "m.room.join_rules", "state_key": "", "content": {
                "join_rule": "restricted",
                "allow": [{ "type": "m.room_membership", "room_id": parent }],
            }}),
            json!({ "type": "m.space.parent", "state_key": parent,
                "content": { "via": [self.server_name], "canonical": true } }),
        ];
        if let Some(enc) = encryption {
            initial.push(json!({ "type": "m.room.encryption", "state_key": "", "content": enc }));
        }
        let invite: Vec<String> = members
            .unwrap_or_default()
            .into_iter()
            .filter(|m| *m != self.bot_user_id)
            .collect();
        // I livelli fanno parte della creazione: niente canali a metà se un passo fallisce.
        let created = self
            .bot_json(
                reqwest::Method::POST,
                "/_matrix/client/v3/createRoom",
                Some(&json!({
                    "name": name,
                    "preset": "private_chat",
                    "visibility": "private",
                    "room_version": version,
                    "initial_state": initial,
                    "invite": invite,
                    "power_level_content_override":
                        channel_levels(&power, &version, &self.bot_user_id),
                })),
            )
            .await?;
        created["room_id"]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| ApiError::Upstream("createRoom senza room_id".into()))
    }

    /// Versione con cui il server crea le stanze.
    async fn default_room_version(&self) -> ApiResult<String> {
        let v = self
            .bot_json(
                reqwest::Method::GET,
                "/_matrix/client/v3/capabilities",
                None,
            )
            .await?;
        v["capabilities"]["m.room_versions"]["default"]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| ApiError::Upstream("versione predefinita delle stanze ignota".into()))
    }

    async fn admin_room(&self) -> ApiResult<String> {
        if let Some(id) = self.admin_room_id.read().await.clone() {
            return Ok(id);
        }
        let v = self
            .bot_json(
                reqwest::Method::GET,
                &format!(
                    "/_matrix/client/v3/directory/room/{}",
                    enc(&self.admin_room_alias)
                ),
                None,
            )
            .await?;
        let id = v["room_id"]
            .as_str()
            .ok_or_else(|| ApiError::Upstream("admin room non trovata".into()))?
            .to_string();
        *self.admin_room_id.write().await = Some(id.clone());
        Ok(id)
    }

    /// Gli admin del server sono i membri della admin room.
    pub async fn is_admin(&self, user_id: &str) -> ApiResult<bool> {
        let room = self.admin_room().await?;
        self.is_joined(&room, user_id).await
    }

    // ---------------- comandi admin ----------------

    /// Invia `!admin <cmd>` nella admin room e attende la risposta del server. `label` è il
    /// nome del comando per errori e log: `cmd` può contenere una password.
    ///
    /// Con `secret` (la password nel comando) comando e risposta si redigono subito dopo, e
    /// la risposta restituita non la contiene più.
    async fn admin_command(
        self: &Arc<Self>,
        label: &'static str,
        cmd: &str,
        secret: Option<&str>,
    ) -> ApiResult<String> {
        let late = |what: &str| ApiError::Upstream(format!("comando admin «{label}»: {what}"));
        let _guard = timeout(ADMIN_QUEUE, self.admin_lock.lock())
            .await
            .map_err(|_| late("troppi comandi in coda"))?;
        let room = self.admin_room().await?;
        let path = format!(
            "/_matrix/client/v3/rooms/{}/send/m.room.message/{}",
            enc(&room),
            txn_id()
        );
        let message = json!({ "msgtype": "m.text", "body": format!("!admin {cmd}") });
        let send = self.bot_json(reqwest::Method::PUT, &path, Some(&message));
        let sent = timeout(ADMIN_SEND, send)
            .await
            .map_err(|_| late("invio scaduto"))??;
        let our_event = sent["event_id"].as_str().unwrap_or_default().to_string();

        let reply = timeout(ADMIN_REPLY, self.wait_reply(&room, &our_event, 40))
            .await
            .unwrap_or(Ok(None));
        if let Some(secret) = secret {
            self.redact(&room, &our_event).await;
            match &reply {
                Ok(Some((id, _))) => self.redact(&room, id).await,
                // La risposta, con la password, può ancora arrivare: la si aspetta a parte.
                _ => {
                    let hs = self.clone();
                    tokio::spawn(async move {
                        for _ in 0..12 {
                            if let Ok(Some((id, _))) = hs.wait_reply(&room, &our_event, 40).await {
                                hs.redact(&room, &id).await;
                                return;
                            }
                        }
                        tracing::warn!("comando admin «{label}»: nessuna risposta da redigere");
                    });
                }
            }
            if let Ok(Some((_, body))) = reply {
                return Ok(body.replace(secret, "•••"));
            }
        }
        match reply? {
            Some((_, body)) => Ok(body),
            None => Err(late("nessuna risposta")),
        }
    }

    /// Cerca la risposta del server al comando `our_event`, `tries` volte ogni 250 ms.
    /// Restituisce id e testo.
    async fn wait_reply(
        &self,
        room: &str,
        our_event: &str,
        tries: usize,
    ) -> ApiResult<Option<(String, String)>> {
        for _ in 0..tries {
            tokio::time::sleep(Duration::from_millis(250)).await;
            let page = self
                .bot_json(
                    reqwest::Method::GET,
                    &format!(
                        "/_matrix/client/v3/rooms/{}/messages?dir=b&limit=20",
                        enc(room)
                    ),
                    None,
                )
                .await?;
            if let Some(ev) = page["chunk"].as_array().and_then(|chunk| {
                find_reply(chunk, our_event, &format!("@conduit:{}", self.server_name))
            }) {
                let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
                return Ok(Some((text(&ev["event_id"]), text(&ev["content"]["body"]))));
            }
        }
        Ok(None)
    }

    /// Cancella il contenuto di un messaggio della admin room (quelli con una password).
    async fn redact(&self, room: &str, event_id: &str) {
        let res = self
            .bot_json(
                reqwest::Method::PUT,
                &format!(
                    "/_matrix/client/v3/rooms/{}/redact/{}/{}",
                    enc(room),
                    enc(event_id),
                    txn_id()
                ),
                Some(&json!({})),
            )
            .await;
        if let Err(e) = res {
            tracing::warn!("messaggio {event_id} con una password non redatto: {e}");
        }
    }

    /// Utenti del server. Con `fresh` si rilegge sempre l'elenco (pannello admin); altrimenti
    /// vale quello in memoria, se recente.
    pub async fn list_users(self: &Arc<Self>, fresh: bool) -> ApiResult<Vec<UserSummary>> {
        let mut cache = self.users_cache.lock().await;
        if !fresh
            && let Some((at, users)) = cache.as_ref()
            && at.elapsed() < USERS_TTL
        {
            return Ok(users.clone());
        }
        let users = self.fetch_users().await?;
        *cache = Some((Instant::now(), users.clone()));
        Ok(users)
    }

    /// Dopo una modifica agli utenti, anche fallita a metà.
    async fn forget_users(&self) {
        *self.users_cache.lock().await = None;
    }

    async fn fetch_users(self: &Arc<Self>) -> ApiResult<Vec<UserSummary>> {
        let out = self.admin_command("users list", "users list", None).await?;
        let admins = {
            let room = self.admin_room().await?;
            self.joined_members(&room).await?.unwrap_or_default()
        };
        let ids: Vec<String> = admin_reply::parse_user_list(&out, &self.server_name)
            .map_err(|e| ApiError::Upstream(format!("users list: {e}")))?
            .into_iter()
            .filter(|id| *id != self.bot_user_id)
            .collect();
        // Nomi in parallelo; l'indice conserva l'ordine dell'elenco.
        let mut names: Vec<Option<String>> = vec![None; ids.len()];
        let mut todo = ids.iter().cloned().enumerate();
        let mut running = JoinSet::new();
        loop {
            while running.len() < PROFILES_PARALLEL
                && let Some((i, id)) = todo.next()
            {
                let hs = self.clone();
                running.spawn(async move {
                    let name = timeout(PROFILE_TIMEOUT, hs.displayname(&id)).await;
                    (i, name.ok().flatten())
                });
            }
            match running.join_next().await {
                Some(Ok((i, name))) => names[i] = name,
                Some(Err(e)) => tracing::warn!("lettura di un profilo: {e}"),
                None => break,
            }
        }
        Ok(ids
            .into_iter()
            .zip(names)
            .map(|(user_id, displayname)| UserSummary {
                displayname,
                admin: admins.contains(&user_id),
                deactivated: false,
                user_id,
            })
            .collect())
    }

    async fn displayname(&self, user_id: &str) -> Option<String> {
        let v = self
            .bot_json(
                reqwest::Method::GET,
                &format!("/_matrix/client/v3/profile/{}", enc(user_id)),
                None,
            )
            .await
            .ok()?;
        v["displayname"].as_str().map(str::to_string)
    }

    pub async fn create_user(
        self: &Arc<Self>,
        localpart: &str,
        password: &str,
        displayname: Option<&str>,
        admin: bool,
    ) -> ApiResult<()> {
        let res = self
            .create_user_inner(localpart, password, displayname, admin)
            .await;
        self.forget_users().await;
        res
    }

    async fn create_user_inner(
        self: &Arc<Self>,
        localpart: &str,
        password: &str,
        displayname: Option<&str>,
        admin: bool,
    ) -> ApiResult<()> {
        let user_id = self.user_id(localpart);
        let out = self
            .admin_command(
                "users create",
                &format!("users create {localpart} {password}"),
                Some(password),
            )
            .await?;
        admin_reply::check_created(&out, &user_id).map_err(|e| {
            if admin_reply::username_taken(&out) {
                ApiError::BadRequest(format!("{user_id} esiste già"))
            } else {
                ApiError::Upstream(e)
            }
        })?;
        if admin {
            let out = self
                .admin_command(
                    "users make-user-admin",
                    &format!("users make-user-admin {user_id}"),
                    None,
                )
                .await?;
            admin_reply::check_made_admin(&out, &user_id).map_err(ApiError::Upstream)?;
        }
        if let Some(name) = displayname.filter(|n| !n.is_empty()) {
            // Il comando admin non imposta il nome: lo fa un login temporaneo.
            let token = self.password_login(localpart, password).await?;
            let _ = self
                .http
                .put(format!(
                    "{}/_matrix/client/v3/profile/{}/displayname",
                    self.base,
                    enc(&user_id)
                ))
                .bearer_auth(&token)
                .json(&json!({ "displayname": name }))
                .send()
                .await;
            let _ = self
                .http
                .post(format!("{}/_matrix/client/v3/logout", self.base))
                .bearer_auth(&token)
                .send()
                .await;
        }
        Ok(())
    }

    pub async fn deactivate_user(self: &Arc<Self>, user_id: &str) -> ApiResult<()> {
        let res = self.deactivate_user_inner(user_id).await;
        self.forget_users().await;
        res
    }

    async fn deactivate_user_inner(self: &Arc<Self>, user_id: &str) -> ApiResult<()> {
        let out = self
            .admin_command(
                "users deactivate",
                &format!("users deactivate {user_id}"),
                None,
            )
            .await?;
        admin_reply::check_deactivated(&out, user_id).map_err(ApiError::BadRequest)?;
        Ok(())
    }

    /// Imposta una nuova password; con `logout` chiude anche tutte le sessioni dell'utente.
    pub async fn reset_password(
        self: &Arc<Self>,
        user_id: &str,
        password: &str,
        logout: bool,
    ) -> ApiResult<()> {
        let flag = if logout { "--logout " } else { "" };
        let out = self
            .admin_command(
                "users reset-password",
                &format!("users reset-password {flag}{user_id} {password}"),
                Some(password),
            )
            .await?;
        admin_reply::check_password_reset(&out, user_id).map_err(ApiError::BadRequest)
    }

    /// Concede o revoca il ruolo di admin del server. Gli admin di Continuwuity sono i
    /// membri della admin room: la revoca abbassa il livello di potere nella stanza e poi
    /// ne fa uscire l'utente.
    pub async fn set_admin(self: &Arc<Self>, user_id: &str, admin: bool) -> ApiResult<()> {
        let res = self.set_admin_inner(user_id, admin).await;
        self.forget_users().await;
        res
    }

    async fn set_admin_inner(self: &Arc<Self>, user_id: &str, admin: bool) -> ApiResult<()> {
        let is_admin = self.is_admin(user_id).await?;
        if admin == is_admin {
            return Ok(());
        }
        if admin {
            let out = self
                .admin_command(
                    "users make-user-admin",
                    &format!("users make-user-admin {user_id}"),
                    None,
                )
                .await?;
            return admin_reply::check_made_admin(&out, user_id).map_err(ApiError::BadRequest);
        }
        let room = self.admin_room().await?;
        let out = self
            .admin_command(
                "users force-demote",
                &format!("users force-demote {user_id} {room}"),
                None,
            )
            .await?;
        // Una revoca interrotta qui ha già abbassato il livello, e ripeterlo è un errore: si
        // prosegue comunque, perché a revocare davvero è l'uscita dalla stanza.
        if let Err(e) = admin_reply::check_demoted(&out, user_id) {
            tracing::warn!(user = %user_id, "force-demote: {e}");
        }
        let out = self
            .admin_command(
                "users force-leave-room",
                &format!("users force-leave-room {user_id} {room}"),
                None,
            )
            .await?;
        admin_reply::check_left(&out, user_id).map_err(ApiError::BadRequest)
    }
}

/// Percorso di un evento di stato (`/rooms/{room}/state/{kind}/{key}`).
pub(crate) fn state_path(room_id: &str, kind: &str, key: &str) -> String {
    format!(
        "/_matrix/client/v3/rooms/{}/state/{kind}/{}",
        enc(room_id),
        enc(key)
    )
}

/// Permessi di una stanza, letti da `m.room.create` e `m.room.power_levels`.
pub struct RoomPower {
    create: Value,
    levels: Value,
}

impl RoomPower {
    /// Livello dell'utente. Nelle stanze v12+ i creatori hanno potere illimitato
    /// (`i64::MAX`) e non compaiono in `users`.
    pub fn level(&self, user_id: &str) -> i64 {
        if is_creator(
            &self.create["content"],
            self.create["sender"].as_str(),
            user_id,
        ) {
            i64::MAX
        } else {
            power_of(&self.levels, user_id)
        }
    }

    /// Può invitare: livello `invite` della stanza (0 se manca), quindi non gli ospiti.
    pub fn can_invite(&self, user_id: &str) -> bool {
        self.level(user_id) >= level_num(&self.levels["invite"]).unwrap_or(0)
    }

    /// È moderatore e ha un livello maggiore di quello di `target`.
    pub fn can_moderate(&self, actor: &str, target: &str) -> bool {
        let level = self.level(actor);
        level >= shared::MODERATOR_POWER && level > self.level(target)
    }
}

/// Vedi [`Homeserver::removed_at`].
fn removal_ts(ev: &Value, user_id: &str) -> Option<u64> {
    let out = matches!(ev["content"]["membership"].as_str(), Some("leave" | "ban"));
    (out && ev["sender"].as_str() != Some(user_id))
        .then(|| ev["origin_server_ts"].as_u64().unwrap_or(u64::MAX))
}

/// Livello numerico; nelle stanze vecchie può essere una stringa.
fn level_num(v: &Value) -> Option<i64> {
    v.as_i64()
        .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
}

/// Risposta del server al comando `our_event` in una pagina di `/messages` (dal più recente).
/// Vale solo un messaggio dell'utente interno del server, altrimenti un altro admin potrebbe
/// falsificarla. Di norma è in reply al comando; in mancanza si accetta il primo senza
/// relazioni.
fn find_reply<'a>(chunk: &'a [Value], our_event: &str, server_user: &str) -> Option<&'a Value> {
    let after: Vec<&Value> = chunk
        .iter()
        .take_while(|ev| ev["event_id"].as_str() != Some(our_event))
        .filter(|ev| {
            ev["type"] == "m.room.message"
                && ev["sender"].as_str() == Some(server_user)
                && ev["content"]["body"].is_string()
        })
        .collect();
    let relation = |ev: &Value| ev["content"]["m.relates_to"].clone();
    after
        .iter()
        .rev()
        .find(|ev| relation(ev)["m.in_reply_to"]["event_id"].as_str() == Some(our_event))
        .or_else(|| after.iter().rev().find(|ev| relation(ev).is_null()))
        .copied()
}

/// Livello di un utente dal contenuto di `m.room.power_levels` (`users`, poi
/// `users_default`, che vale 0 se manca). I valori possono essere stringhe nelle stanze
/// vecchie.
fn power_of(levels: &Value, user_id: &str) -> i64 {
    levels["users"]
        .get(user_id)
        .and_then(level_num)
        .or_else(|| level_num(&levels["users_default"]))
        .unwrap_or(0)
}

/// Nelle stanze v12+ (MSC4289) il creatore e gli `additional_creators` hanno potere
/// illimitato.
fn is_creator(create: &Value, sender: Option<&str>, user_id: &str) -> bool {
    creators_unlimited(create["room_version"].as_str().unwrap_or("1"))
        && (sender == Some(user_id)
            || create["additional_creators"]
                .as_array()
                .is_some_and(|a| a.iter().any(|c| c.as_str() == Some(user_id))))
}

/// Dalla v12 il creatore ha potere illimitato e non può comparire in `users`.
fn creators_unlimited(version: &str) -> bool {
    version.parse::<u32>().is_ok_and(|v| v >= 12) || version.contains("hydra")
}

/// `m.room.power_levels` di un canale nuovo: gli stessi permessi della stanza madre, con i
/// suoi creatori come proprietari e il bot che lo crea.
fn channel_levels(parent: &RoomPower, version: &str, bot: &str) -> Value {
    let mut users = parent.levels["users"]
        .as_object()
        .cloned()
        .unwrap_or_default();
    let content = &parent.create["content"];
    let creators = parent.create["sender"].as_str().into_iter().chain(
        content["additional_creators"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str),
    );
    if creators_unlimited(content["room_version"].as_str().unwrap_or("1")) {
        for c in creators {
            users.insert(c.to_string(), json!(shared::OWNER_POWER));
        }
    }
    users.remove(bot);
    if !creators_unlimited(version) {
        users.insert(bot.to_string(), json!(shared::OWNER_POWER));
    }
    // I valori mancanti si scrivono con il predefinito della specifica: quelli del preset di
    // `createRoom` potrebbero essere diversi.
    let mut out = json!({ "users": users });
    for (key, default) in [
        ("users_default", 0),
        ("events_default", 0),
        ("state_default", 50),
        ("invite", 0),
        ("kick", 50),
        ("ban", 50),
        ("redact", 50),
    ] {
        out[key] = json!(level_num(&parent.levels[key]).unwrap_or(default));
    }
    for key in ["events", "notifications"] {
        if parent.levels[key].is_object() {
            out[key] = parent.levels[key].clone();
        }
    }
    out
}

#[cfg(test)]
mod power_tests {
    use super::{RoomPower, channel_levels, find_reply, is_creator, power_of, removal_ts};
    use serde_json::json;

    #[test]
    fn livelli_di_potere() {
        let pl = json!({ "users": { "@a:x": 100, "@b:x": "50" }, "users_default": 0 });
        assert_eq!(power_of(&pl, "@a:x"), 100);
        assert_eq!(power_of(&pl, "@b:x"), 50);
        assert_eq!(power_of(&pl, "@c:x"), 0);
        assert_eq!(power_of(&json!({}), "@c:x"), 0);
    }

    #[test]
    fn risposta_ai_comandi_admin() {
        let msg = |id: &str, sender: &str, reply: Option<&str>| {
            let mut c = json!({ "msgtype": "m.text", "body": id });
            if let Some(r) = reply {
                c["m.relates_to"] = json!({ "m.in_reply_to": { "event_id": r } });
            }
            json!({ "type": "m.room.message", "event_id": id, "sender": sender, "content": c })
        };
        let server = "@conduit:x";
        let find = |chunk: &[serde_json::Value]| {
            find_reply(chunk, "$cmd", server).map(|e| e["event_id"].as_str().unwrap().to_string())
        };
        // Un altro admin non può rispondere al posto del server.
        let finta = msg("$finta", "@a:x", Some("$cmd"));
        assert_eq!(find(&[finta.clone(), msg("$cmd", "@bot:x", None)]), None);
        // La risposta a un altro comando, o più vecchia del nostro, non conta.
        let chunk = [
            msg("$altra", server, Some("$altro")),
            msg("$ok", server, Some("$cmd")),
            finta,
            msg("$cmd", "@bot:x", None),
            msg("$vecchia", server, None),
        ];
        assert_eq!(find(&chunk).as_deref(), Some("$ok"));
        assert_eq!(find(&chunk[2..]), None);
        assert_eq!(find(&[msg("$r", server, None)]).as_deref(), Some("$r"));
    }

    #[test]
    fn creatori_v12() {
        let v12 = json!({ "room_version": "12", "additional_creators": ["@b:x"] });
        assert!(is_creator(&v12, Some("@a:x"), "@a:x"));
        assert!(is_creator(&v12, Some("@a:x"), "@b:x"));
        assert!(!is_creator(&v12, Some("@a:x"), "@c:x"));
        assert!(!is_creator(
            &json!({ "room_version": "11" }),
            Some("@a:x"),
            "@a:x"
        ));
    }

    #[test]
    fn permessi_del_canale() {
        let parent = RoomPower {
            create: json!({ "sender": "@o:x",
                "content": { "room_version": "12", "additional_creators": ["@o2:x"] } }),
            levels: json!({
                "users": { "@bot:x": 0, "@m:x": 50, "@g:x": -10 },
                "events_default": -10, "invite": 50,
                "events": { "it.faxmachine.board.post": 0 },
            }),
        };
        let pl = channel_levels(&parent, "12", "@bot:x");
        assert_eq!(
            pl["users"],
            json!({ "@m:x": 50, "@g:x": -10, "@o:x": 100, "@o2:x": 100 }),
            "nelle v12 il creatore (il bot) non compare"
        );
        assert_eq!(pl["invite"], 50);
        assert_eq!(pl["events_default"], -10);
        assert_eq!(pl["state_default"], 50);
        assert_eq!(pl["events"]["it.faxmachine.board.post"], 0);
        assert_eq!(
            channel_levels(&parent, "11", "@bot:x")["users"]["@bot:x"],
            100
        );
    }

    #[test]
    fn chi_puo_invitare_e_moderare() {
        let room = |invite: serde_json::Value| RoomPower {
            create: json!({ "sender": "@o:x", "content": { "room_version": "12" } }),
            levels: json!({ "users": { "@m:x": 50, "@g:x": -10 }, "invite": invite }),
        };
        let r = room(json!(null));
        assert!(r.can_invite("@membro:x") && r.can_invite("@o:x"));
        assert!(!r.can_invite("@g:x"), "gli ospiti non invitano");
        let r = room(json!(50));
        assert!(!r.can_invite("@membro:x") && r.can_invite("@m:x"));
        assert!(r.can_moderate("@m:x", "@membro:x"));
        assert!(!r.can_moderate("@m:x", "@m:x") && !r.can_moderate("@m:x", "@o:x"));
        assert!(!r.can_moderate("@membro:x", "@g:x"));
    }

    #[test]
    fn espulso_o_uscito_da_solo() {
        let ev = |m: &str, sender: &str| json!({ "sender": sender, "origin_server_ts": 5000, "content": { "membership": m } });
        assert_eq!(removal_ts(&ev("leave", "@mod:x"), "@a:x"), Some(5000));
        assert_eq!(removal_ts(&ev("ban", "@mod:x"), "@a:x"), Some(5000));
        assert_eq!(removal_ts(&ev("leave", "@a:x"), "@a:x"), None);
        assert_eq!(removal_ts(&ev("join", "@a:x"), "@a:x"), None);
    }
}
