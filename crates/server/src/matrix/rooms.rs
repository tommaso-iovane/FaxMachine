//! Stanze: membri, livelli di potere, inviti e canali.
use std::{
    collections::HashSet,
    sync::Arc,
    time::{Duration, Instant},
};

use serde_json::{Value, json};

use super::{Homeserver, Members, MembersSlot, enc};
use crate::error::{ApiError, ApiResult};

/// Validità dei membri di una stanza in memoria: le uscite li invalidano subito (`sync.rs`),
/// questo è il ritardo massimo se la sync è ferma.
const MEMBERS_TTL: Duration = Duration::from_secs(5);
/// Massimo di stanze con i membri in memoria.
const MEMBERS_MAX: usize = 500;

impl Homeserver {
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

    pub(super) fn bot_missing(&self) -> ApiError {
        ApiError::BadRequest(format!(
            "il servizio {} non è membro della stanza: invitalo per abilitare file e chiamate",
            self.bot_user_id
        ))
    }

    pub(super) fn members_slot(&self, room_id: &str) -> MembersSlot {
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
    pub(super) async fn cached_members(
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
    pub(super) async fn default_room_version(&self) -> ApiResult<String> {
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
mod tests {
    use super::{RoomPower, channel_levels, is_creator, power_of, removal_ts};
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
