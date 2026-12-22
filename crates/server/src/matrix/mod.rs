//! Integrazione con Continuwuity.
//!
//! Continuwuity non espone un'API HTTP di amministrazione: la gestione utenti
//! avviene inviando comandi `!admin ...` nella admin room. Il backend usa un
//! account di servizio ("bot"), amministratore del server, che:
//! - esegue i comandi admin e legge la risposta del server;
//! - entra nelle stanze dell'app (su invito) per poter verificare i membri;
//! - valida gli OpenID token dei client.
mod admin;
mod admin_reply;
mod client;
mod rooms;
pub mod sync;

pub(crate) use rooms::state_path;

use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, atomic::AtomicU64},
    time::{Duration, Instant},
};

use shared::UserSummary;
use tokio::sync::{Mutex, RwLock};

use crate::config::Config;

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
}
