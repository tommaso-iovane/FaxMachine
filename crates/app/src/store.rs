//! Stato globale della UI (signals) alimentato dai task Matrix.
use std::collections::{HashMap, HashSet};

use dioxus::{
    core::{Task, spawn_forever},
    prelude::*,
};
use futures::{StreamExt, channel::mpsc};
use matrix_sdk::Client;

use crate::{
    api::Api,
    matrix::{
        self, AppEvent, BOARD_COMMENT_EVENT_TYPE, Delivery, LocalUpdate, RoomInfo, TimelineItem,
    },
    ui::call::CallSession,
};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum View {
    Rooms,
    Admin,
    Settings,
}

/// Parte della cronologia di una stanza caricata (e tenuta in cache) dal client.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum History {
    Chat,
    Board,
}

impl History {
    /// Nome della cronologia nella cache locale.
    fn tag(self) -> &'static str {
        match self {
            History::Chat => "chat",
            History::Board => "board",
        }
    }

    fn types(self) -> &'static [&'static str] {
        match self {
            History::Chat => &["m.room.message", "m.reaction"],
            History::Board => &[shared::BOARD_POST_EVENT_TYPE, BOARD_COMMENT_EVENT_TYPE],
        }
    }

    fn limit(self) -> u32 {
        match self {
            History::Chat => 100,
            History::Board => 500,
        }
    }
}

#[derive(Clone, Copy)]
pub struct Store {
    pub client: Signal<Option<Client>>,
    pub api: Signal<Option<Api>>,
    pub rooms: Signal<Vec<RoomInfo>>,
    pub timelines: Signal<HashMap<String, Vec<TimelineItem>>>,
    /// Cronologie già caricate: cambiando stanza si mostrano subito dalla cache.
    pub loaded: Signal<HashSet<(String, History)>>,
    /// Caricamenti in corso (si legge solo con `peek`, non guida il rendering).
    inflight: Signal<HashSet<(String, History)>>,
    /// Cronologie in cache con un buco (la sync ha saltato eventi): si ricaricano
    /// alla prossima apertura. Solo `peek`.
    stale: Signal<HashSet<(String, History)>>,
    /// Token per caricare la parte più vecchia della cronologia (scorrendo verso l'alto);
    /// `None` se si è già all'inizio della stanza.
    older: Signal<HashMap<(String, History), Option<String>>>,
    /// Pagine vecchie in caricamento (per l'indicatore in cima alla chat).
    pub paginating: Signal<HashSet<(String, History)>>,
    /// Comandi AI in corso: stanza e testo da mostrare, una voce per richiesta.
    pub generating: Signal<Vec<(String, &'static str)>>,
    /// URL presigned dei media già ottenuti, con la scadenza (ms). Riusare lo stesso URL
    /// permette al browser di servire il file dalla cache invece di riscaricarlo.
    media_urls: Signal<HashMap<(String, String), (String, u64)>>,
    /// La sync raggiunge il server. Falso durante un'interruzione di rete.
    pub online: Signal<bool>,
    pub selected: Signal<Option<String>>,
    pub view: Signal<View>,
    pub error: Signal<Option<String>>,
    /// Chiamata in corso: sopravvive alla navigazione tra stanze e schede.
    pub call: Signal<CallSession>,
    /// Richiesta di aprire la scheda «Chiamata» della stanza selezionata.
    pub call_focus: Signal<bool>,
    /// La vista della chiamata in corso è aperta (gli avvisi si mostrano lì dentro).
    pub call_view: Signal<bool>,
    /// Messaggi diretti e menzioni non letti per stanza (badge nella barra laterale).
    pub unread: Signal<HashMap<String, u32>>,
    /// Canale aperto per ogni stanza (id della stanza Matrix del canale; manca = General).
    pub channel: Signal<HashMap<String, String>>,
    /// Canale vocale mostrato nella scheda «Chiamata» di ogni stanza (manca = General).
    pub voice: Signal<HashMap<String, String>>,
    /// Bacheche segnate come lette in questa sessione (ms), in attesa che gli account
    /// data arrivino con la sync.
    board_seen: Signal<HashMap<String, u64>>,
    /// Menu contestuale di una stanza o di un canale (clic destro nella barra laterale).
    pub room_menu: Signal<Option<crate::ui::shell::RoomMenuAt>>,
    /// Chiamata in arrivo (banner globale con suoneria), vedi `notify`.
    pub incoming: Signal<Option<crate::notify::IncomingCall>>,
    /// Verifica di una sessione in corso (dialogo globale).
    pub verification: Signal<Option<crate::verify::Flow>>,
    /// Nome visualizzato dell'utente corrente (profilo Matrix).
    pub display_name: Signal<Option<String>>,
    /// Tema scuro attivo (specchio di `window.faxTheme`).
    pub dark: Signal<bool>,
    /// Foto profilo per MXID (`data:` URL; `None` = nessuna foto). Manca la chiave finché
    /// non è stata chiesta.
    pub avatars: Signal<HashMap<String, Option<String>>>,
    /// Foto profilo in download (solo `peek`).
    avatar_inflight: Signal<HashSet<String>>,
    /// Anteprime dei link per URL (`None` = la pagina non ne ha o non risponde).
    pub previews: Signal<HashMap<String, Option<shared::LinkPreview>>>,
    /// Immagine aperta a tutto schermo.
    pub viewer: Signal<Option<crate::ui::chat::Viewer>>,
    /// Menu contestuale di un'immagine (clic destro): copia e scarica.
    pub image_menu: Signal<Option<crate::ui::chat::ImageMenu>>,
    /// Canale vocale in cui si chiede conferma prima di entrare.
    pub voice_join: Signal<Option<String>>,
    /// Presenza degli utenti per MXID (dagli eventi `m.presence` della sync).
    pub presence: Signal<HashMap<String, matrix::Presence>>,
    /// Pannello di ricerca aperto.
    pub search: Signal<Option<crate::ui::search::SearchOpen>>,
    /// Evento a cui portare la vista (risultato della ricerca).
    pub jump: Signal<Option<crate::ui::search::Jump>>,
    /// Link d'invito aperto o incollato, in attesa di conferma (token).
    pub pending_invite: Signal<Option<String>>,
    /// Profilo utente aperto (MXID).
    pub profile: Signal<Option<String>>,
    /// Menu contestuale di un utente aperto (clic destro su avatar o nome).
    pub user_menu: Signal<Option<crate::ui::user::UserMenuAt>>,
    /// C'è almeno una webcam: senza, i comandi della camera spariscono. Vero finché non
    /// si sa (`ui::call::watch_camera`).
    pub has_camera: Signal<bool>,
    preview_inflight: Signal<HashSet<String>>,
    tasks: Signal<Vec<Task>>,
}

impl Store {
    pub fn new() -> Self {
        Self {
            client: Signal::new(None),
            api: Signal::new(None),
            rooms: Signal::new(Vec::new()),
            timelines: Signal::new(HashMap::new()),
            loaded: Signal::new(HashSet::new()),
            inflight: Signal::new(HashSet::new()),
            stale: Signal::new(HashSet::new()),
            older: Signal::new(HashMap::new()),
            paginating: Signal::new(HashSet::new()),
            generating: Signal::new(Vec::new()),
            media_urls: Signal::new(HashMap::new()),
            online: Signal::new(true),
            selected: Signal::new(None),
            view: Signal::new(View::Rooms),
            error: Signal::new(None),
            call: Signal::new(CallSession::default()),
            call_focus: Signal::new(false),
            call_view: Signal::new(false),
            incoming: Signal::new(None),
            verification: Signal::new(None),
            unread: Signal::new(HashMap::new()),
            channel: Signal::new(HashMap::new()),
            voice: Signal::new(HashMap::new()),
            board_seen: Signal::new(HashMap::new()),
            room_menu: Signal::new(None),
            display_name: Signal::new(None),
            dark: Signal::new(false),
            avatars: Signal::new(HashMap::new()),
            avatar_inflight: Signal::new(HashSet::new()),
            previews: Signal::new(HashMap::new()),
            viewer: Signal::new(None),
            image_menu: Signal::new(None),
            voice_join: Signal::new(None),
            presence: Signal::new(HashMap::new()),
            search: Signal::new(None),
            jump: Signal::new(None),
            pending_invite: Signal::new(None),
            profile: Signal::new(None),
            user_menu: Signal::new(None),
            has_camera: Signal::new(true),
            preview_inflight: Signal::new(HashSet::new()),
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

    /// Foto profilo di un utente: la scarica la prima volta che serve (il componente si
    /// aggiorna quando arriva). `None` finché non c'è o se l'utente non ne ha una.
    pub fn avatar(self, user_id: &str) -> Option<String> {
        if let Some(v) = self.avatars.read().get(user_id) {
            return v.clone();
        }
        let client = self.client.peek().clone()?;
        let mut inflight = self.avatar_inflight;
        if !inflight.write().insert(user_id.to_string()) {
            return None;
        }
        let uid = user_id.to_string();
        let mut avatars = self.avatars;
        spawn_forever(async move {
            // Anche un errore (es. 404 di un profilo senza foto) si ricorda come «nessuna
            // foto»: altrimenti ogni render ripeterebbe la richiesta. Si riprova quando
            // l'utente cambia profilo (`forget_avatar`) o al prossimo accesso.
            let url = matrix::avatar_data_url(&client, &uid)
                .await
                .unwrap_or_else(|e| {
                    tracing::debug!("foto profilo di {uid}: {e}");
                    None
                });
            avatars.write().insert(uid.clone(), url);
            inflight.write().remove(&uid);
        });
        None
    }

    /// Dimentica la foto profilo in cache di un utente (ha cambiato profilo).
    pub fn forget_avatar(self, user_id: &str) {
        let mut avatars = self.avatars;
        if avatars.peek().contains_key(user_id) {
            avatars.write().remove(user_id);
        }
    }

    /// Anteprima del link, dalla cache o chiesta al backend la prima volta.
    pub fn link_preview(self, url: &str) -> Option<shared::LinkPreview> {
        if let Some(v) = self.previews.read().get(url) {
            return v.clone();
        }
        let api = self.api.peek().clone()?;
        let mut inflight = self.preview_inflight;
        if !inflight.write().insert(url.to_string()) {
            return None;
        }
        let u = url.to_string();
        let mut previews = self.previews;
        spawn_forever(async move {
            // Anche un errore si ricorda come «nessuna anteprima»: non si riprova a ogni
            // render.
            let p = api.link_preview(&u).await.ok().flatten();
            previews.write().insert(u.clone(), p);
            inflight.write().remove(&u);
        });
        None
    }

    /// La cronologia `kind` della stanza è già in cache?
    pub fn is_loaded(&self, room_id: &str, kind: History) -> bool {
        self.loaded.read().contains(&(room_id.to_string(), kind))
    }

    /// Carica la cronologia solo se non è in cache o se ha un buco: gli eventi nuovi
    /// arrivano già con la sync, riscaricarla a ogni apertura sprecherebbe banda.
    pub async fn ensure_history(self, room_id: String, kind: History) {
        let key = (room_id.clone(), kind);
        if !self.loaded.peek().contains(&key) || self.stale.peek().contains(&key) {
            self.load_history(room_id, kind).await;
        }
    }

    /// URL presigned (inline) di un file della stanza, dalla cache se ancora valido.
    /// `fresh` ignora la cache (es. il media ha dato errore).
    pub async fn media_url(mut self, room_id: &str, path: &str, fresh: bool) -> Option<String> {
        let key = (room_id.to_string(), path.to_string());
        let now = crate::net::now_ms();
        if !fresh
            && let Some((url, exp)) = self.media_urls.peek().get(&key)
            && *exp > now
        {
            return Some(url.clone());
        }
        let (url, ttl) = self
            .api()
            .download_url_ttl(room_id, path, true)
            .await
            .ok()?;
        // Margine di un minuto: un URL che scade durante il download fallirebbe.
        let exp = now + ttl.saturating_sub(60) * 1000;
        self.media_urls.write().insert(key, (url.clone(), exp));
        Some(url)
    }

    /// Carica (o aggiorna) la cronologia `kind` della stanza e la segna come in cache.
    /// Le richieste doppie per la stessa stanza mentre una è in corso vengono ignorate.
    pub async fn load_history(mut self, room_id: String, kind: History) {
        let key = (room_id.clone(), kind);
        if !self.inflight.write().insert(key.clone()) {
            return;
        }
        let Some(client) = self.client.peek().clone() else {
            self.inflight.write().remove(&key);
            return;
        };
        let room = matrix::room(&client, &room_id);
        // Prima apertura: la cronologia salvata in locale si mostra subito, mentre quella
        // aggiornata arriva dalla rete (o non arriva, se la rete manca).
        let mut from_cache: Option<HashSet<String>> = None;
        if let Ok(room) = &room
            && !self.loaded.peek().contains(&key)
            && let Some(cached) = matrix::cached_history(room, kind.tag()).await
        {
            from_cache = Some(cached.items.iter().map(|i| i.event_id.clone()).collect());
            self.push_items(cached.items);
            self.older.write().insert(key.clone(), cached.older);
            self.loaded.write().insert(key.clone());
        }
        let res = match &room {
            Ok(room) => matrix::load_history(room, kind.types(), kind.limit(), None).await,
            Err(e) => Err(anyhow::anyhow!("{e}")),
        };
        match res {
            Ok(page) => {
                if let Ok(room) = &room {
                    matrix::cache_history(room, kind.tag(), &page).await;
                }
                let fresh_older = page.older.clone();
                match from_cache {
                    // La pagina nuova non tocca quella in cache: in mezzo c'è un buco.
                    // Si tolgono i messaggi in cache e si riparte dalla pagina nuova.
                    Some(ids) if !page.items.iter().any(|i| ids.contains(&i.event_id)) => {
                        if let Some(list) = self.timelines.write().get_mut(&room_id) {
                            list.retain(|i| !ids.contains(&i.event_id));
                        }
                        self.older.write().insert(key.clone(), fresh_older);
                    }
                    Some(_) => {}
                    // Il primo caricamento fissa il punto da cui proseguire all'indietro;
                    // uno successivo (buco nella sync) non deve far ripartire lo
                    // scorrimento.
                    None => {
                        if !self.older.peek().contains_key(&key) {
                            self.older.write().insert(key.clone(), fresh_older);
                        }
                    }
                }
                self.push_items(page.items);
                self.stale.write().remove(&key);
            }
            Err(e) => {
                // Si riprova alla prossima apertura o quando torna la rete. Senza rete
                // l'errore non si mostra: lo dice già l'indicatore di connessione.
                self.stale.write().insert(key.clone());
                if *self.online.peek() {
                    self.set_error(format!("{e:#}"));
                }
            }
        }
        self.inflight.write().remove(&key);
        // Anche in caso di errore: lo skeleton non deve restare per sempre.
        if !self.loaded.peek().contains(&key) {
            self.loaded.write().insert(key);
        }
    }

    /// C'è ancora cronologia più vecchia da caricare?
    pub fn has_older(&self, room_id: &str, kind: History) -> bool {
        self.older
            .read()
            .get(&(room_id.to_string(), kind))
            .is_some_and(Option::is_some)
    }

    /// Come [`Self::has_older`], senza sottoscrivere il componente.
    pub fn has_older_peek(&self, room_id: &str, kind: History) -> bool {
        self.older
            .peek()
            .get(&(room_id.to_string(), kind))
            .is_some_and(Option::is_some)
    }

    /// Carica la pagina di cronologia precedente a quella già in cache (scorrimento
    /// infinito verso l'alto). Una sola richiesta per volta per stanza.
    pub async fn load_older(mut self, room_id: String, kind: History) {
        let key = (room_id.clone(), kind);
        let Some(Some(from)) = self.older.peek().get(&key).cloned() else {
            return;
        };
        if !self.paginating.write().insert(key.clone()) {
            return;
        }
        let Some(client) = self.client.peek().clone() else {
            self.paginating.write().remove(&key);
            return;
        };
        let res = match matrix::room(&client, &room_id) {
            Ok(room) => matrix::load_history(&room, kind.types(), kind.limit(), Some(from)).await,
            Err(e) => Err(e),
        };
        match res {
            Ok(page) => {
                self.push_items(page.items);
                self.older.write().insert(key.clone(), page.older);
            }
            Err(e) => {
                if *self.online.peek() {
                    self.set_error(format!("{e:#}"));
                }
            }
        }
        self.paginating.write().remove(&key);
    }

    /// Istante fino al quale la bacheca della stanza (o canale) è letta.
    fn board_read_ts(&self, room_id: &str) -> u64 {
        let synced = self
            .rooms
            .read()
            .iter()
            .find(|r| r.room_id == room_id)
            .and_then(|r| r.board_read)
            .unwrap_or(0);
        let local = self.board_seen.read().get(room_id).copied().unwrap_or(0);
        synced.max(local)
    }

    /// Post della bacheca di altri utenti non ancora letti (badge accanto al canale).
    pub fn board_unread(&self, room_id: &str) -> u32 {
        let read = self.board_read_ts(room_id);
        let me = self
            .client
            .peek()
            .as_ref()
            .and_then(|c| c.user_id().map(|u| u.to_string()))
            .unwrap_or_default();
        self.timelines
            .read()
            .get(room_id)
            .map(|list| {
                list.iter()
                    .filter(|i| {
                        matches!(i.kind, matrix::ItemKind::Post { .. })
                            && i.sender != me
                            && i.ts > read
                    })
                    .count() as u32
            })
            .unwrap_or(0)
    }

    /// Non letti di un canale: post della bacheca più messaggi diretti e menzioni.
    pub fn channel_unread(&self, room_id: &str) -> u32 {
        self.board_unread(room_id) + self.unread.read().get(room_id).copied().unwrap_or(0)
    }

    /// Non letti di una stanza: i suoi e quelli di tutti i suoi canali.
    pub fn room_unread(&self, room: &RoomInfo) -> u32 {
        self.channel_unread(&room.room_id)
            + room
                .children
                .iter()
                .map(|c| self.channel_unread(c))
                .sum::<u32>()
    }

    /// Segna letta la bacheca fino a `ts` (di default l'ultimo post caricato), anche sugli
    /// altri dispositivi.
    pub fn mark_board_read(mut self, room_id: &str, ts: Option<u64>) {
        let ts = ts.unwrap_or_else(|| {
            self.timelines
                .peek()
                .get(room_id)
                .and_then(|l| {
                    l.iter()
                        .filter(|i| matches!(i.kind, matrix::ItemKind::Post { .. }))
                        .map(|i| i.ts)
                        .max()
                })
                .unwrap_or(0)
                .max(crate::net::now_ms())
        });
        if self
            .board_seen
            .peek()
            .get(room_id)
            .is_some_and(|t| *t >= ts)
        {
            return;
        }
        self.board_seen.write().insert(room_id.to_string(), ts);
        let Some(client) = self.client.peek().clone() else {
            return;
        };
        let rid = room_id.to_string();
        spawn_forever(async move {
            if let Ok(room) = matrix::room(&client, &rid)
                && let Err(e) = crate::channels::set_board_read(&room, ts).await
            {
                tracing::warn!("bacheca non segnata come letta: {e:#}");
            }
        });
    }

    /// «Segna come letto» dal menu: bacheca, menzioni e ricevuta di lettura della stanza
    /// (o canale) e, per una stanza, di tutti i suoi canali.
    pub fn mark_read(mut self, room_id: &str, with_channels: bool) {
        let mut ids = vec![room_id.to_string()];
        if with_channels && let Some(r) = self.rooms.peek().iter().find(|r| r.room_id == room_id) {
            ids.extend(r.children.iter().cloned());
        }
        for id in &ids {
            if self.unread.peek().contains_key(id) {
                self.unread.write().remove(id);
            }
            self.mark_board_read(id, None);
        }
        let Some(client) = self.client.peek().clone() else {
            return;
        };
        spawn_forever(async move {
            for id in ids {
                if let Ok(room) = matrix::room(&client, &id) {
                    let _ = matrix::mark_read(&room).await;
                }
            }
        });
    }

    /// Canale aperto della stanza (la stanza stessa per «General»).
    pub fn open_channel(&self, room_id: &str) -> String {
        self.channel
            .read()
            .get(room_id)
            .cloned()
            .unwrap_or_else(|| room_id.to_string())
    }

    /// Canale vocale della scheda «Chiamata» (la stanza stessa per «General»).
    pub fn open_voice(&self, room_id: &str) -> String {
        self.voice
            .read()
            .get(room_id)
            .cloned()
            .unwrap_or_else(|| room_id.to_string())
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
        self.api.set(Some(api.clone()));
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
        let profile_client = client.clone();
        spawn_forever(async move {
            if let Ok(name) = matrix::display_name(&profile_client).await {
                self.display_name.set(name);
            }
            let tz =
                document::eval("return Intl.DateTimeFormat().resolvedOptions().timeZone || '';")
                    .await
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_string))
                    .unwrap_or_default();
            if let Err(e) = matrix::sync_timezone(&profile_client, &tz).await {
                tracing::debug!("fuso orario non pubblicato: {e:#}");
            }
        });

        let (tx, mut rx) = mpsc::unbounded::<AppEvent>();
        // Sessione col backend in sottofondo: con una rete lenta l'app non deve restare
        // ferma ad aspettarla. Il backend non è indispensabile per chat e bacheca.
        let login_tx = tx.clone();
        spawn_forever(async move {
            match api.login().await {
                Ok(_) => {
                    // Aggiorna chi legge `api` (es. il menu admin) e ricalcola le stanze,
                    // che dipendono dal bot di servizio.
                    self.api.write();
                    let _ = login_tx.unbounded_send(AppEvent::RoomsChanged);
                }
                Err(e) => self.set_error(format!("Backend non raggiungibile: {e:#}")),
            }
        });
        let send_queue = spawn_forever(matrix::run_send_queue(client.clone(), tx.clone()));
        let sync = spawn_forever(matrix::run_sync(client.clone(), tx));
        // Precarica in sottofondo, una alla volta, la cronologia di ogni stanza in cui si
        // entra: aprendola dopo, i messaggi sono già pronti.
        let (pre_tx, mut pre_rx) = mpsc::unbounded::<(String, History)>();
        let prefetch = spawn_forever(async move {
            while let Some((rid, kind)) = pre_rx.next().await {
                // Con una connessione lenta o il risparmio dati si carica solo ciò che
                // l'utente apre davvero.
                if crate::net::constrained() || !*self.online.peek() {
                    continue;
                }
                if !self.loaded.peek().contains(&(rid.clone(), kind)) {
                    self.load_history(rid, kind).await;
                }
            }
        });
        let recv = spawn_forever(async move {
            // Inviti a messaggi diretti già accettati (in attesa che la sync lo confermi).
            let mut joining = HashSet::<String>::new();
            let mut queued = HashSet::<String>::new();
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
                        // Canali delle stanze in cui si è entrati: come su Discord se ne fa
                        // parte da soli (invito del backend o join rule `restricted`).
                        for parent in list.iter().filter(|r| !r.invited && r.parent.is_none()) {
                            for child in &parent.children {
                                let joined = list.iter().any(|r| &r.room_id == child && !r.invited);
                                if !joined && joining.insert(child.clone()) {
                                    let (c, child) = (client.clone(), child.clone());
                                    spawn_forever(async move {
                                        if let Err(e) =
                                            crate::channels::join_channel(&c, &child).await
                                        {
                                            tracing::warn!("canale {child} non raggiunto: {e:#}");
                                        }
                                    });
                                }
                            }
                        }
                        // Bacheca mai segnata come letta: per le stanze già esistenti vale
                        // «letta fino ad ora» (niente badge per tutti i post vecchi), per i
                        // canali nuovi conta tutto.
                        for r in list.iter().filter(|r| {
                            !r.invited
                                && r.dm.is_none()
                                && r.parent.is_none()
                                && r.board_read.is_none()
                        }) {
                            if !self.board_seen.peek().contains_key(&r.room_id) {
                                self.mark_board_read(&r.room_id, Some(crate::net::now_ms()));
                            }
                        }
                        // Prima la stanza aperta, poi le altre.
                        let selected = self.selected.peek().clone();
                        let mut joined: Vec<_> = list.iter().filter(|r| !r.invited).collect();
                        joined.sort_by_key(|r| Some(&r.room_id) != selected.as_ref());
                        for r in joined {
                            if queued.insert(r.room_id.clone()) {
                                let _ = pre_tx.unbounded_send((r.room_id.clone(), History::Chat));
                                if r.dm.is_none() {
                                    let _ =
                                        pre_tx.unbounded_send((r.room_id.clone(), History::Board));
                                }
                            }
                        }
                        if *self.rooms.peek() != list {
                            self.rooms.set(list);
                        }
                    }
                    AppEvent::Timeline(item) => {
                        crate::notify::on_message(self, &item);
                        self.push_items(vec![*item]);
                    }
                    AppEvent::Local(up) => self.apply_local(*up),
                    AppEvent::VerificationRequest { user_id, flow_id } => {
                        spawn_forever(crate::verify::incoming(self, user_id, flow_id));
                    }
                    AppEvent::CallNotify(n) => crate::notify::on_call(self, n),
                    AppEvent::Profile(uid) => self.forget_avatar(&uid),
                    AppEvent::Presence(p) => {
                        if self.presence.peek().get(&p.user_id) != Some(&p) {
                            self.presence.write().insert(p.user_id.clone(), p);
                        }
                    }
                    AppEvent::Online(v) => {
                        self.online.set(v);
                        // Tornata la rete: riparte la coda di invio (si ferma sugli errori
                        // di rete).
                        if v {
                            let c = client.clone();
                            spawn_forever(async move { c.send_queue().set_enabled(true).await });
                        }
                        // Tornata la rete: ricarica ciò che la stanza aperta non è riuscita
                        // a scaricare.
                        let open = self.selected.peek().clone();
                        if v && let Some(rid) = open {
                            for kind in [History::Chat, History::Board] {
                                let key = (rid.clone(), kind);
                                if self.stale.peek().contains(&key) {
                                    spawn_forever(self.load_history(rid.clone(), kind));
                                }
                            }
                        }
                    }
                    AppEvent::Gap(rid) => {
                        let open = self.selected.peek().as_deref() == Some(rid.as_str());
                        for kind in [History::Chat, History::Board] {
                            let key = (rid.clone(), kind);
                            if !self.loaded.peek().contains(&key) {
                                continue;
                            }
                            if open {
                                spawn_forever(self.load_history(rid.clone(), kind));
                            } else {
                                self.stale.write().insert(key);
                            }
                        }
                    }
                    AppEvent::SyncError(e) => {
                        self.set_error(format!("Sessione non più valida, rifai l'accesso: {e}"))
                    }
                }
            }
        });
        let idle = spawn_forever(watch_idle());
        self.tasks.set(vec![sync, recv, prefetch, send_queue, idle]);
    }

    /// Aggiorna le eco locali con lo stato della coda di invio.
    fn apply_local(mut self, up: LocalUpdate) {
        let (room_id, txn) = match &up {
            LocalUpdate::New(item) => {
                self.push_items(vec![(**item).clone()]);
                return;
            }
            LocalUpdate::Sent { room_id, txn, .. }
            | LocalUpdate::Failed { room_id, txn, .. }
            | LocalUpdate::Retrying { room_id, txn }
            | LocalUpdate::Cancelled { room_id, txn } => (room_id.clone(), txn.clone()),
        };
        let mut tl = self.timelines.write();
        let Some(list) = tl.get_mut(&room_id) else {
            return;
        };
        let is_echo =
            |i: &TimelineItem| i.delivery != Delivery::Sent && i.txn.as_ref() == Some(&txn);
        match up {
            LocalUpdate::Sent { event_id, .. } => {
                if list.iter().any(|i| i.event_id == event_id) {
                    list.retain(|i| !is_echo(i)); // la sync è arrivata prima
                } else if let Some(i) = list.iter_mut().find(|i| is_echo(i)) {
                    i.event_id = event_id;
                    i.delivery = Delivery::Sent;
                }
            }
            LocalUpdate::Failed {
                error, recoverable, ..
            } => {
                if let Some(i) = list.iter_mut().find(|i| is_echo(i)) {
                    i.delivery = Delivery::Failed { error, recoverable };
                }
            }
            LocalUpdate::Retrying { .. } => {
                if let Some(i) = list.iter_mut().find(|i| is_echo(i)) {
                    i.delivery = Delivery::Sending;
                }
            }
            LocalUpdate::Cancelled { .. } => list.retain(|i| !is_echo(i)),
            LocalUpdate::New(_) => {}
        }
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
        self.loaded.set(HashSet::new());
        self.inflight.set(HashSet::new());
        self.stale.set(HashSet::new());
        self.older.set(HashMap::new());
        self.paginating.set(HashSet::new());
        self.generating.set(Vec::new());
        self.media_urls.set(HashMap::new());
        self.avatars.set(HashMap::new());
        self.previews.set(HashMap::new());
        self.viewer.set(None);
        self.image_menu.set(None);
        self.voice_join.set(None);
        self.presence.set(HashMap::new());
        self.profile.set(None);
        self.user_menu.set(None);
        self.search.set(None);
        self.jump.set(None);
        self.online.set(true);
        self.selected.set(None);
        self.display_name.set(None);
        crate::notify::dismiss(self);
        self.unread.set(HashMap::new());
        self.channel.set(HashMap::new());
        self.voice.set(HashMap::new());
        self.board_seen.set(HashMap::new());
        self.room_menu.set(None);
        self.verification.set(None);
        self.view.set(View::Rooms);
    }

    /// Inserisce elementi nella timeline della stanza evitando duplicati. Un evento vero
    /// sostituisce l'eco locale con lo stesso transaction id.
    pub fn push_items(mut self, items: Vec<TimelineItem>) {
        if items.is_empty() {
            return;
        }
        let mut tl = self.timelines.write();
        for item in items {
            let list = tl.entry(item.room_id.clone()).or_default();
            // Una cancellazione non si mostra: toglie l'evento (es. una reazione ritirata).
            if let matrix::ItemKind::Redaction { redacts } = &item.kind {
                list.retain(|i| i.event_id != *redacts);
                continue;
            }
            if item.delivery == Delivery::Sent
                && let Some(txn) = &item.txn
            {
                list.retain(|i| i.delivery == Delivery::Sent || i.txn.as_ref() != Some(txn));
            } else if let Some(txn) = &item.txn
                && list.iter().any(|i| i.txn.as_ref() == Some(txn))
            {
                continue; // eco di un messaggio già arrivato con la sync
            }
            if !list.iter().any(|i| i.event_id == item.event_id) {
                list.push(item);
            }
        }
        for list in tl.values_mut() {
            list.sort_by_key(|i| i.ts);
        }
    }
}

/// Senza tastiera, mouse o tocchi per questo tempo si risulta «assente».
const IDLE_AFTER_MS: u64 = 5 * 60 * 1000;

/// Segue l'attività dell'utente nella pagina e aggiorna [`matrix::IDLE`], che la sync
/// manda al server come presenza.
async fn watch_idle() {
    let _ = document::eval(
        r#"if (!window.__faxActivity) {
  window.__faxActivity = Date.now();
  const bump = () => { window.__faxActivity = Date.now(); };
  for (const ev of ["keydown", "pointerdown", "pointermove", "wheel", "touchstart", "focus"])
    window.addEventListener(ev, bump, { passive: true, capture: true });
}"#,
    );
    loop {
        if let Ok(v) =
            document::eval("return Date.now() - (window.__faxActivity || Date.now());").await
            && let Some(ms) = v.as_f64()
        {
            matrix::IDLE.store(
                ms as u64 > IDLE_AFTER_MS,
                std::sync::atomic::Ordering::Relaxed,
            );
        }
        matrix_sdk::sleep::sleep(std::time::Duration::from_secs(30)).await;
    }
}
