//! Integrazione con Continuwuity.
//!
//! Continuwuity non espone un'API HTTP di amministrazione: la gestione utenti
//! avviene inviando comandi `!admin ...` nella admin room. Il backend usa un
//! account di servizio ("bot"), amministratore del server, che:
//! - esegue i comandi admin e legge la risposta del server;
//! - entra nelle stanze dell'app (su invito) per poter verificare i membri;
//! - valida gli OpenID token dei client.
use std::{collections::HashSet, sync::Arc, time::Duration};

use serde::Deserialize;
use serde_json::{Value, json};
use shared::UserSummary;
use tokio::sync::{Mutex, RwLock};

use crate::{
    admin_reply,
    config::Config,
    error::{ApiError, ApiResult},
};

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
}

fn enc(s: &str) -> String {
    urlencoding::encode(s).into_owned()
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
        }
    }

    pub fn user_id(&self, localpart: &str) -> String {
        format!("@{localpart}:{}", self.server_name)
    }

    fn is_local(&self, user_id: &str) -> bool {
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

    async fn bot_json(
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

    async fn joined_members(&self, room_id: &str) -> ApiResult<Option<HashSet<String>>> {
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

    /// `Ok(true)` se l'utente è membro; errore esplicito se il bot non è nella stanza.
    pub async fn is_room_member(&self, room_id: &str, user_id: &str) -> ApiResult<bool> {
        match self.joined_members(room_id).await? {
            Some(m) => Ok(m.contains(user_id)),
            None => Err(ApiError::BadRequest(format!(
                "il servizio {} non è membro della stanza: invitalo per abilitare file e chiamate",
                self.bot_user_id
            ))),
        }
    }

    /// Livello di potere dell'utente nella stanza (`m.room.power_levels`). Nelle stanze
    /// v12+ i creatori hanno potere illimitato (`i64::MAX`) e non compaiono in `users`.
    pub async fn power_level(&self, room_id: &str, user_id: &str) -> ApiResult<i64> {
        let state = |kind: &str| format!("/_matrix/client/v3/rooms/{}/state/{kind}/", enc(room_id));
        // Evento completo, non solo il contenuto: serve anche il mittente (il creatore).
        let create = self
            .bot_json(
                reqwest::Method::GET,
                &format!("{}?format=event", state("m.room.create")),
                None,
            )
            .await?;
        if is_creator(&create["content"], create["sender"].as_str(), user_id) {
            return Ok(i64::MAX);
        }
        let levels = self
            .bot_json(reqwest::Method::GET, &state("m.room.power_levels"), None)
            .await?;
        Ok(power_of(&levels, user_id))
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
        let state = |room: &str, kind: &str| {
            format!("/_matrix/client/v3/rooms/{}/state/{kind}/", enc(room))
        };
        let create = self
            .bot_json(
                reqwest::Method::GET,
                &format!("{}?format=event", state(parent, "m.room.create")),
                None,
            )
            .await?;
        let levels = self
            .bot_json(
                reqwest::Method::GET,
                &state(parent, "m.room.power_levels"),
                None,
            )
            .await?;
        let encryption = self
            .bot_json(
                reqwest::Method::GET,
                &state(parent, "m.room.encryption"),
                None,
            )
            .await
            .ok();
        let members = self.joined_members(parent).await?.unwrap_or_default();
        let server = self
            .bot_user_id
            .split_once(':')
            .map(|(_, s)| s.to_string())
            .unwrap_or_default();
        let mut initial = vec![
            json!({ "type": "m.room.join_rules", "state_key": "", "content": {
                "join_rule": "restricted",
                "allow": [{ "type": "m.room_membership", "room_id": parent }],
            }}),
            json!({ "type": "m.space.parent", "state_key": parent,
                "content": { "via": [server], "canonical": true } }),
        ];
        if let Some(enc) = encryption {
            initial.push(json!({ "type": "m.room.encryption", "state_key": "", "content": enc }));
        }
        let invite: Vec<&String> = members.iter().filter(|m| **m != self.bot_user_id).collect();
        let created = self
            .bot_json(
                reqwest::Method::POST,
                "/_matrix/client/v3/createRoom",
                Some(&json!({
                    "name": name,
                    "preset": "private_chat",
                    "visibility": "private",
                    "initial_state": initial,
                    "invite": invite,
                })),
            )
            .await?;
        let room_id = created["room_id"]
            .as_str()
            .ok_or_else(|| ApiError::Upstream("createRoom senza room_id".into()))?
            .to_string();
        // Ruoli: quelli della stanza, più i suoi creatori come proprietari. Il bot resta
        // com'è (creatore nelle v12, già a 100 nelle versioni precedenti).
        let mut pl = self
            .bot_json(
                reqwest::Method::GET,
                &state(&room_id, "m.room.power_levels"),
                None,
            )
            .await?;
        let pl_users = channel_users(&pl, &levels, &create, &self.bot_user_id);
        pl["users"] = Value::Object(pl_users);
        pl["events_default"] = levels["events_default"].clone();
        if pl["events_default"].is_null() {
            pl["events_default"] = json!(0);
        }
        if let Some(post) = levels["events"].get(shared::BOARD_POST_EVENT_TYPE) {
            pl["events"][shared::BOARD_POST_EVENT_TYPE] = post.clone();
        }
        self.bot_json(
            reqwest::Method::PUT,
            &state(&room_id, "m.room.power_levels"),
            Some(&pl),
        )
        .await?;
        Ok(room_id)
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
        Ok(self
            .joined_members(&room)
            .await?
            .is_some_and(|m| m.contains(user_id)))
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
        let _guard = self.admin_lock.lock().await;
        let room = self.admin_room().await?;
        let sent = self
            .bot_json(
                reqwest::Method::PUT,
                &format!(
                    "/_matrix/client/v3/rooms/{}/send/m.room.message/{}",
                    enc(&room),
                    txn_id()
                ),
                Some(&json!({ "msgtype": "m.text", "body": format!("!admin {cmd}") })),
            )
            .await?;
        let our_event = sent["event_id"].as_str().unwrap_or_default().to_string();

        let reply = self.wait_reply(&room, &our_event, 40).await;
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
            None => Err(ApiError::Upstream(format!(
                "nessuna risposta al comando admin «{label}»"
            ))),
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

    pub async fn list_users(self: &Arc<Self>) -> ApiResult<Vec<UserSummary>> {
        let out = self.admin_command("users list", "users list", None).await?;
        let admins = {
            let room = self.admin_room().await?;
            self.joined_members(&room).await?.unwrap_or_default()
        };
        let ids = admin_reply::parse_user_list(&out, &self.server_name)
            .map_err(|e| ApiError::Upstream(format!("users list: {e}")))?;
        let mut users = Vec::new();
        for id in ids.into_iter().filter(|id| *id != self.bot_user_id) {
            users.push(UserSummary {
                displayname: self.displayname(&id).await,
                admin: admins.contains(&id),
                deactivated: false,
                user_id: id,
            });
        }
        Ok(users)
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
        admin_reply::check_demoted(&out, user_id).map_err(ApiError::BadRequest)?;
        let out = self
            .admin_command(
                "users force-leave-room",
                &format!("users force-leave-room {user_id} {room}"),
                None,
            )
            .await?;
        admin_reply::check_left(&out, user_id).map_err(ApiError::BadRequest)
    }

    // ---------------- auto-join ----------------

    /// Loop di sync del bot: accetta gli inviti a stanze provenienti da utenti locali.
    pub async fn run_invite_loop(&self) {
        let filter = json!({
            "room": { "timeline": { "limit": 0 }, "state": { "lazy_load_members": true } },
            "presence": { "types": [] }, "account_data": { "types": [] }
        })
        .to_string();
        let mut since: Option<String> = None;
        loop {
            let mut path = format!(
                "/_matrix/client/v3/sync?timeout=30000&filter={}",
                enc(&filter)
            );
            if let Some(s) = &since {
                path.push_str(&format!("&since={}", enc(s)));
            }
            match self.bot_json(reqwest::Method::GET, &path, None).await {
                Ok(v) => {
                    since = v["next_batch"].as_str().map(str::to_string);
                    if let Some(invites) = v["rooms"]["invite"].as_object() {
                        for (room_id, data) in invites {
                            let inviter = data["invite_state"]["events"]
                                .as_array()
                                .and_then(|evs| {
                                    evs.iter().find(|e| {
                                        e["type"] == "m.room.member"
                                            && e["state_key"].as_str()
                                                == Some(self.bot_user_id.as_str())
                                    })
                                })
                                .and_then(|e| e["sender"].as_str())
                                .unwrap_or_default();
                            let path = if self.is_local(inviter) {
                                tracing::info!(%room_id, %inviter, "bot: entro nella stanza");
                                format!("/_matrix/client/v3/rooms/{}/join", enc(room_id))
                            } else {
                                tracing::warn!(%room_id, %inviter, "bot: invito esterno rifiutato");
                                format!("/_matrix/client/v3/rooms/{}/leave", enc(room_id))
                            };
                            if let Err(e) = self
                                .bot_json(reqwest::Method::POST, &path, Some(&json!({})))
                                .await
                            {
                                tracing::warn!("bot: join/leave {room_id}: {e}");
                            }
                        }
                    }
                }
                Err(e) => {
                    tracing::warn!("bot sync: {e}");
                    tokio::time::sleep(Duration::from_secs(5)).await;
                }
            }
        }
    }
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
    let num = |v: &Value| {
        v.as_i64()
            .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
    };
    levels["users"]
        .get(user_id)
        .and_then(num)
        .or_else(|| num(&levels["users_default"]))
        .unwrap_or(0)
}

/// Nelle stanze v12+ (MSC4289) il creatore e gli `additional_creators` hanno potere
/// illimitato.
fn is_creator(create: &Value, sender: Option<&str>, user_id: &str) -> bool {
    let version = create["room_version"].as_str().unwrap_or("1");
    let v12 = version.parse::<u32>().is_ok_and(|v| v >= 12) || version.contains("hydra");
    v12 && (sender == Some(user_id)
        || create["additional_creators"]
            .as_array()
            .is_some_and(|a| a.iter().any(|c| c.as_str() == Some(user_id))))
}

/// Utenti del `m.room.power_levels` di un canale nuovo: quelli del canale (il bot),
/// quelli della stanza madre e i suoi creatori come proprietari.
fn channel_users(
    channel: &Value,
    parent: &Value,
    create: &Value,
    bot: &str,
) -> serde_json::Map<String, Value> {
    let mut users = channel["users"].as_object().cloned().unwrap_or_default();
    if let Some(p) = parent["users"].as_object() {
        for (u, l) in p {
            if u != bot {
                users.insert(u.clone(), l.clone());
            }
        }
    }
    let content = &create["content"];
    let creators = create["sender"].as_str().into_iter().chain(
        content["additional_creators"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str),
    );
    for c in creators {
        if c != bot {
            users.insert(c.to_string(), json!(shared::OWNER_POWER));
        }
    }
    users
}

#[cfg(test)]
mod power_tests {
    use super::{channel_users, find_reply, is_creator, power_of};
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
    fn ruoli_del_canale() {
        let channel = json!({ "users": { "@bot:x": 100 } });
        let parent = json!({ "users": { "@bot:x": 0, "@m:x": 50, "@g:x": -10 } });
        let create = json!({ "sender": "@o:x", "content": { "additional_creators": ["@o2:x"] } });
        let u = channel_users(&channel, &parent, &create, "@bot:x");
        assert_eq!(u["@bot:x"], 100);
        assert_eq!(u["@m:x"], 50);
        assert_eq!(u["@g:x"], -10);
        assert_eq!(u["@o:x"], 100);
        assert_eq!(u["@o2:x"], 100);
    }
}
