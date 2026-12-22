//! Comandi `!admin` nella admin room: elenco, creazione e modifica degli utenti.
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use serde_json::{Value, json};
use shared::UserSummary;
use tokio::{task::JoinSet, time::timeout};

use super::{Homeserver, admin_reply, enc, txn_id};
use crate::error::{ApiError, ApiResult};

/// Validità della rubrica in memoria.
const USERS_TTL: Duration = Duration::from_secs(60);
/// Profili letti insieme per la rubrica.
const PROFILES_PARALLEL: usize = 8;
const PROFILE_TIMEOUT: Duration = Duration::from_secs(5);
/// Tempi di un comando admin: attesa del turno, invio e risposta. In tutto meno dei 30 s
/// dopo cui il client rinuncia.
const ADMIN_QUEUE: Duration = Duration::from_secs(10);
const ADMIN_SEND: Duration = Duration::from_secs(5);
const ADMIN_REPLY: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 10 });

impl Homeserver {
    pub(super) async fn admin_room(&self) -> ApiResult<String> {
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

    /// Invia `!admin <cmd>` nella admin room e attende la risposta del server. `label` è il
    /// nome del comando per errori e log: `cmd` può contenere una password.
    ///
    /// Con `secret` (la password nel comando) comando e risposta si redigono subito dopo, e
    /// la risposta restituita non la contiene più.
    pub(super) async fn admin_command(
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
    pub(super) async fn wait_reply(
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
    pub(super) async fn redact(&self, room: &str, event_id: &str) {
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
    pub(super) async fn forget_users(&self) {
        *self.users_cache.lock().await = None;
    }

    pub(super) async fn fetch_users(self: &Arc<Self>) -> ApiResult<Vec<UserSummary>> {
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

    pub(super) async fn displayname(&self, user_id: &str) -> Option<String> {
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

    pub(super) async fn create_user_inner(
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

    pub(super) async fn deactivate_user_inner(self: &Arc<Self>, user_id: &str) -> ApiResult<()> {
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

    pub(super) async fn set_admin_inner(
        self: &Arc<Self>,
        user_id: &str,
        admin: bool,
    ) -> ApiResult<()> {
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

#[cfg(test)]
mod tests {
    use super::find_reply;
    use serde_json::json;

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
}
