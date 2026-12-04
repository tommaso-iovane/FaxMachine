//! Stato globale della UI (signals) alimentato dai task Matrix.
use std::collections::HashMap;

use dioxus::{
    core::{Task, spawn_forever},
    prelude::*,
};
use futures::{StreamExt, channel::mpsc};
use matrix_sdk::Client;

use crate::{
    api::Api,
    matrix::{self, AppEvent, RoomInfo, TimelineItem},
    ui::call::CallSession,
};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum View {
    Rooms,
    Admin,
}

#[derive(Clone, Copy)]
pub struct Store {
    pub client: Signal<Option<Client>>,
    pub api: Signal<Option<Api>>,
    pub rooms: Signal<Vec<RoomInfo>>,
    pub timelines: Signal<HashMap<String, Vec<TimelineItem>>>,
    pub selected: Signal<Option<String>>,
    pub view: Signal<View>,
    pub error: Signal<Option<String>>,
    /// Chiamata in corso: sopravvive alla navigazione tra stanze e schede.
    pub call: Signal<CallSession>,
    /// Richiesta di aprire la scheda «Chiamata» della stanza selezionata.
    pub call_focus: Signal<bool>,
    tasks: Signal<Vec<Task>>,
}

impl Store {
    pub fn new() -> Self {
        Self {
            client: Signal::new(None),
            api: Signal::new(None),
            rooms: Signal::new(Vec::new()),
            timelines: Signal::new(HashMap::new()),
            selected: Signal::new(None),
            view: Signal::new(View::Rooms),
            error: Signal::new(None),
            call: Signal::new(CallSession::default()),
            call_focus: Signal::new(false),
            tasks: Signal::new(Vec::new()),
        }
    }

    pub fn set_error(mut self, msg: impl Into<String>) {
        self.error.set(Some(msg.into()));
    }

    pub fn report<T>(self, r: anyhow::Result<T>) -> Option<T> {
        match r {
            Ok(v) => Some(v),
            Err(e) => {
                self.set_error(format!("{e:#}"));
                None
            }
        }
    }

    pub fn client(&self) -> Client {
        self.client
            .read()
            .clone()
            .expect("client non inizializzato")
    }

    pub fn api(&self) -> Api {
        self.api.read().clone().expect("api non inizializzata")
    }

    /// MXID dell'account di servizio del backend, se la sessione col backend è attiva.
    pub fn bot(&self) -> Option<String> {
        self.api.peek().as_ref().and_then(|a| a.service_user_id())
    }

    /// Apre (o crea) il messaggio diretto con `user_id` e lo seleziona.
    pub async fn open_dm(mut self, user_id: &str) -> bool {
        let bot = self.bot();
        let res = matrix::open_dm(&self.client(), user_id, bot.as_deref()).await;
        match self.report(res) {
            Some(id) => {
                self.selected.set(Some(id));
                self.view.set(View::Rooms);
                true
            }
            None => false,
        }
    }

    /// Avvia sessione backend, sync Matrix e il ricevitore degli eventi.
    pub async fn start(mut self, client: Client, api_url: &str) {
        let api = Api::new(api_url, client.clone());
        if let Err(e) = api.login().await {
            // Il backend non è indispensabile per chat/bacheca: segnala e prosegui.
            self.set_error(format!("Backend non raggiungibile: {e:#}"));
        }
        self.api.set(Some(api));
        // Riapre l'ultima stanza visitata, se l'utente ne fa ancora parte (una stanza
        // non ancora nello store locale, es. dopo un login nuovo, arriva con la sync).
        if let Some(uid) = client.user_id()
            && let Some(rid) = crate::persist::load_last_room(uid.as_str())
        {
            let still_member = matrix::room(&client, &rid).map_or(true, |r| {
                !matches!(
                    r.state(),
                    matrix_sdk::RoomState::Left | matrix_sdk::RoomState::Banned
                )
            });
            if still_member {
                self.selected.set(Some(rid));
                self.view.set(View::Rooms);
            }
        }
        self.client.set(Some(client.clone()));

        let (tx, mut rx) = mpsc::unbounded::<AppEvent>();
        let sync = spawn_forever(matrix::run_sync(client.clone(), tx));
        let recv = spawn_forever(async move {
            // Inviti a messaggi diretti già accettati (in attesa che la sync lo confermi).
            let mut joining = std::collections::HashSet::<String>::new();
            while let Some(ev) = rx.next().await {
                match ev {
                    AppEvent::RoomsChanged => {
                        let bot = self.bot();
                        let list = matrix::room_list(&client, bot.as_deref()).await;
                        // Come su Discord, i messaggi diretti di utenti dello stesso server
                        // non chiedono conferma: si entra subito.
                        let server = client.user_id().map(|u| u.server_name().to_string());
                        for r in list.iter().filter(|r| r.invited) {
                            let local =
                                r.dm.as_deref()
                                    .and_then(|d| d.split_once(':'))
                                    .map(|(_, s)| s.to_string());
                            if local.is_some()
                                && local == server
                                && joining.insert(r.room_id.clone())
                                && let Ok(room) = matrix::room(&client, &r.room_id)
                            {
                                spawn_forever(async move {
                                    let _ = room.join().await;
                                });
                            }
                        }
                        if *self.rooms.peek() != list {
                            self.rooms.set(list);
                        }
                    }
                    AppEvent::Timeline(item) => self.push_items(vec![item]),
                    AppEvent::SyncError(e) => self.set_error(format!("Sync interrotta: {e}")),
                }
            }
        });
        self.tasks.set(vec![sync, recv]);
    }

    pub async fn logout(mut self) {
        crate::ui::call::leave_call(self).await;
        let client = self.client.peek().clone();
        for t in self.tasks.write().drain(..) {
            t.cancel();
        }
        if let Some(c) = client {
            matrix::logout(&c).await;
        }
        self.client.set(None);
        self.api.set(None);
        self.rooms.set(Vec::new());
        self.timelines.set(HashMap::new());
        self.selected.set(None);
        self.view.set(View::Rooms);
    }

    /// Inserisce elementi nella timeline della stanza evitando duplicati.
    pub fn push_items(mut self, items: Vec<TimelineItem>) {
        if items.is_empty() {
            return;
        }
        let mut tl = self.timelines.write();
        for item in items {
            let list = tl.entry(item.room_id.clone()).or_default();
            if !list.iter().any(|i| i.event_id == item.event_id) {
                list.push(item);
            }
        }
        for list in tl.values_mut() {
            list.sort_by_key(|i| i.ts);
        }
    }
}
