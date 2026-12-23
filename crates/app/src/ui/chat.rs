//! Chat della stanza: markdown, file condivisi (cartella `__chat`), menzioni `@utente`,
//! emoji e reazioni, GIF, anteprime dei link e trascinamento dei file.
use std::collections::HashMap;

use dioxus::{html::HasFileData, prelude::*};

use crate::{
    markdown::{self, Highlight},
    matrix::{self, CHAT_FOLDER, ChatFile, ChatGif, ItemKind, MediaKind, MemberInfo, TimelineItem},
    store::{History, Store},
    ui::{
        EmptyState,
        commands::{self, Input},
        day_of,
        emoji::{self, EmojiPicker, QUICK_REACTIONS},
        files::{human_size, open_url},
        format_day, format_ts,
        gifs::GifPicker,
        icons::{Avatar, Icon},
        short_name,
        user::{UserAvatar, UserName},
    },
};

const MAX_SUGGESTIONS: usize = 6;
/// Nome della voce `@room` nell'autocompletamento.
const ROOM_LABEL: &str = "Tutta la stanza";
/// Messaggi consecutivi dello stesso autore entro questo intervallo si raggruppano.
const GROUP_MS: u64 = 5 * 60 * 1000;
/// Id della textarea del composer (inserimento delle emoji alla posizione del cursore).
const INPUT_ID: &str = "chat-input";

/// Se l'ultima parola della bozza è `@qualcosa`, restituisce `qualcosa`.
fn mention_query(draft: &str) -> Option<&str> {
    if draft.ends_with(char::is_whitespace) {
        return None;
    }
    let token = draft.rsplit(char::is_whitespace).next()?;
    let q = token.strip_prefix('@')?;
    (!q.contains('@')).then_some(q)
}

/// Sostituisce l'ultima parola `@…` della bozza con la menzione completa.
fn apply_mention(draft: &str, localpart: &str) -> String {
    let cut = draft.rfind('@').unwrap_or(draft.len());
    format!("{}@{localpart} ", &draft[..cut])
}

/// Nome libero nella cartella: `foto.png` → `foto-2.png` se già presente.
pub(crate) fn unique_name(name: &str, taken: &[String]) -> String {
    if !taken.iter().any(|t| t == name) {
        return name.to_string();
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, format!(".{e}")),
        _ => (name, String::new()),
    };
    (2..)
        .map(|n| format!("{stem}-{n}{ext}"))
        .find(|c| !taken.contains(c))
        .unwrap()
}

/// Primo link `http(s)` del messaggio, fuori dal codice: è quello che riceve l'anteprima.
fn first_link(body: &str) -> Option<String> {
    // Dividendo sui backtick, i pezzi dispari stanno dentro `codice` o nei blocchi.
    for seg in body.split('`').step_by(2) {
        let Some(i) = seg.find("https://").or_else(|| seg.find("http://")) else {
            continue;
        };
        let rest = &seg[i..];
        let end = rest
            .find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\''))
            .unwrap_or(rest.len());
        let mut url = &rest[..end];
        // Punteggiatura finale della frase (e la parentesi di un link markdown).
        loop {
            let trimmed = url.trim_end_matches(['.', ',', ';', ':', '!', '?', '*', '_', ']']);
            let trimmed = if trimmed.ends_with(')') && !trimmed.contains('(') {
                &trimmed[..trimmed.len() - 1]
            } else {
                trimmed
            };
            if trimmed == url {
                break;
            }
            url = trimmed;
        }
        if url.len() > "https://".len() && !url.starts_with("https://matrix.to/") {
            return Some(url.to_string());
        }
    }
    None
}

/// Anteprima di una riga di un messaggio, per la citazione delle risposte.
fn reply_snippet(kind: &ItemKind) -> String {
    let ItemKind::Message {
        body, file, gif, ..
    } = kind
    else {
        return String::new();
    };
    if let Some(f) = file {
        return format!("📎 {}", f.name);
    }
    if gif.is_some() {
        return "GIF".into();
    }
    let line = body.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    let mut out: String = line.chars().take(120).collect();
    if line.chars().count() > 120 || body.lines().filter(|l| !l.trim().is_empty()).count() > 1 {
        out.push('…');
    }
    out
}

/// Scorre fino al messaggio citato e lo evidenzia per un attimo.
pub(crate) fn jump_to(event_id: &str) {
    let id = serde_json::to_string(event_id).unwrap_or_default();
    document::eval(&format!(
        r#"const el = document.querySelector('[data-event="' + CSS.escape({id}) + '"]');
if (el) {{
  el.scrollIntoView({{ block: "center", behavior: "smooth" }});
  el.classList.remove("flash");
  void el.offsetWidth;
  el.classList.add("flash");
  setTimeout(() => el.classList.remove("flash"), 1600);
}}"#
    ));
}

/// Reazioni con la stessa emoji a un messaggio.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ReactionGroup {
    pub key: String,
    pub users: Vec<String>,
    /// La propria reazione: (event id, transaction id), per ritirarla.
    pub mine: Option<(String, Option<String>)>,
}

/// Raggruppa le reazioni della stanza per messaggio, nell'ordine in cui sono arrivate.
fn group_reactions(items: &[TimelineItem], me: &str) -> HashMap<String, Vec<ReactionGroup>> {
    let mut out: HashMap<String, Vec<ReactionGroup>> = HashMap::new();
    for i in items {
        let ItemKind::Reaction { target, key } = &i.kind else {
            continue;
        };
        let groups = out.entry(target.clone()).or_default();
        let idx = match groups.iter().position(|g| g.key == *key) {
            Some(p) => p,
            None => {
                groups.push(ReactionGroup {
                    key: key.clone(),
                    users: Vec::new(),
                    mine: None,
                });
                groups.len() - 1
            }
        };
        let g = &mut groups[idx];
        if g.users.contains(&i.sender) {
            continue;
        }
        g.users.push(i.sender.clone());
        if i.sender == me {
            g.mine = Some((i.event_id.clone(), i.txn.clone()));
        }
    }
    out
}

/// Aggiunge o ritira la propria reazione `key` al messaggio `target`.
fn toggle_reaction(
    store: Store,
    room_id: String,
    target: String,
    key: String,
    mine: Option<(String, Option<String>)>,
) {
    // `spawn_forever`: togliere l'ultima reazione smonta la barra che ha avviato il task.
    dioxus::core::spawn_forever(async move {
        let Some(room) = store.report(matrix::room(&store.client(), &room_id)) else {
            return;
        };
        let res = match mine {
            Some((event_id, txn)) => {
                // Si toglie subito dalla vista: la cancellazione arriva poi con la sync.
                let mut timelines = store.timelines;
                if let Some(list) = timelines.write().get_mut(&room_id) {
                    list.retain(|i| i.event_id != event_id);
                }
                matrix::redact(&room, &event_id, txn.as_deref()).await
            }
            None => {
                emoji::remember(&key);
                matrix::send_reaction(&room, &target, &key).await
            }
        };
        store.report(res);
    });
}

/// Un file da caricare in chat: scelto o trascinato (`FileData`), oppure incollato
/// dagli appunti (byte già letti dalla pagina).
pub(crate) enum Upload {
    File(dioxus::html::FileData),
    Bytes {
        name: String,
        content_type: Option<String>,
        bytes: Vec<u8>,
    },
}

impl Upload {
    fn name(&self) -> String {
        match self {
            Upload::File(f) => f.name(),
            Upload::Bytes { name, .. } => name.clone(),
        }
    }

    fn content_type(&self) -> Option<String> {
        match self {
            Upload::File(f) => f.content_type(),
            Upload::Bytes { content_type, .. } => content_type.clone(),
        }
    }

    async fn bytes(self) -> Result<Vec<u8>, String> {
        match self {
            Upload::File(f) => f
                .read_bytes()
                .await
                .map(|b| b.to_vec())
                .map_err(|e| e.to_string()),
            Upload::Bytes { bytes, .. } => Ok(bytes),
        }
    }
}

/// Nome di un'immagine incollata dagli appunti: i browser la chiamano «image.png» (o
/// niente), quindi si usa la data e l'ora locali (`stamp`, dalla pagina).
fn pasted_name(name: &str, content_type: &str, stamp: &str) -> String {
    let generic = name.is_empty() || name.eq_ignore_ascii_case("image.png") || !name.contains('.');
    if !generic {
        return name.to_string();
    }
    let ext = match content_type {
        "image/jpeg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/bmp" => "bmp",
        "image/svg+xml" => "svg",
        t if t.starts_with("image/") => "png",
        _ => "bin",
    };
    format!("Incollata {stamp}.{ext}")
}

/// Carica i file nella cartella `__chat` della stanza e li annuncia in chat.
/// Immagine negli appunti letta dall'app, per le webview che non la danno alla pagina
/// (solo WebKitGTK sul desktop Linux; altrove la pagina basta e qui non arriva niente).
async fn native_clipboard_image() -> Option<Vec<u8>> {
    #[cfg(all(feature = "desktop", target_os = "linux"))]
    return crate::webview::clipboard_image().await;
    #[cfg(not(all(feature = "desktop", target_os = "linux")))]
    None
}

async fn upload_files(
    store: Store,
    room_id: String,
    files: Vec<dioxus::html::FileData>,
    uploading: Signal<usize>,
    percent: Signal<Option<u8>>,
) {
    upload_all(
        store,
        room_id,
        files.into_iter().map(Upload::File).collect(),
        uploading,
        percent,
    )
    .await
}

async fn upload_all(
    store: Store,
    room_id: String,
    files: Vec<Upload>,
    mut uploading: Signal<usize>,
    mut percent: Signal<Option<u8>>,
) {
    if files.is_empty() {
        return;
    }
    let api = store.api();
    let Some(room) = store.report(matrix::room(&store.client(), &room_id)) else {
        return;
    };
    for file in files {
        uploading += 1;
        let name = file.name();
        let ct = file.content_type();
        match file.bytes().await {
            Ok(bytes) => {
                let big = bytes.len() > crate::api::MULTIPART_THRESHOLD;
                let on_progress = move |sent: u64, total: u64| {
                    if let Some(pct) = (sent * 100).checked_div(total) {
                        let mut p = percent;
                        let v = Some(pct as u8);
                        if *p.peek() != v {
                            p.set(v);
                        }
                    }
                };
                let res = share_bytes(&api, &room, &name, ct, bytes, &on_progress).await;
                percent.set(None);
                if let Err(e) = res {
                    store.set_error(crate::ui::files::upload_error(&name, big, e));
                }
            }
            Err(e) => store.set_error(format!("Lettura {name}: {e}")),
        }
        uploading -= 1;
    }
}

/// Carica un file nella cartella `__chat` della stanza e lo annuncia in chat.
pub(crate) async fn share_bytes(
    api: &crate::api::Api,
    room: &matrix_sdk::Room,
    name: &str,
    content_type: Option<String>,
    bytes: Vec<u8>,
    on_progress: &dyn Fn(u64, u64),
) -> anyhow::Result<()> {
    let room_id = room.room_id().as_str();
    let path = matrix::attachment_path(room_id, CHAT_FOLDER, name, &bytes);
    let mut cf = ChatFile::new(path.clone(), name.to_string(), content_type.clone(), &bytes);
    api.upload_file_progress(room_id, &path, content_type, bytes.clone(), on_progress)
        .await?;
    matrix::attachment_done(&path);
    crate::thumb::attach(api, room_id, &mut cf, &bytes).await;
    matrix::send_file(room, &cf).await
}

/// Inserisce del testo alla posizione del cursore nel composer (come se fosse digitato:
/// l'evento `input` aggiorna la bozza).
fn insert_at_cursor(text: &str) {
    let js = format!(
        r#"const t = document.getElementById("{INPUT_ID}");
if (t) {{
  const s = t.selectionStart ?? t.value.length, e = t.selectionEnd ?? s;
  t.setRangeText({}, s, e, "end");
  t.dispatchEvent(new Event("input", {{ bubbles: true }}));
  t.focus();
}}"#,
        serde_json::to_string(text).unwrap_or_default()
    );
    document::eval(&js);
}

/// Finestra aperta sopra il composer.
#[derive(Clone, Debug, PartialEq)]
enum Popover {
    None,
    Emoji,
    Gif,
    /// Scelta della reazione al messaggio con questo event id.
    React(String),
}

/// Sostituisce il testo del composer. La textarea non è controllata (niente `value`):
/// con un attributo `value` legato alla bozza, scrivendo veloce un render in ritardo
/// riscriveva il campo con un valore vecchio e i caratteri saltavano. Il DOM si tocca
/// solo per i cambi fatti dal codice (invio, menzione, emoji).
fn set_draft(mut draft: Signal<String>, text: String) {
    document::eval(&format!(
        r#"const t = document.getElementById("{INPUT_ID}");
if (t) {{ t.value = {}; t.selectionStart = t.selectionEnd = t.value.length; }}"#,
        serde_json::to_string(&text).unwrap_or_default()
    ));
    draft.set(text);
}

#[component]
pub fn Chat(room_id: String) -> Element {
    let store = use_context::<Store>();
    let uploading = use_signal(|| 0usize);
    let percent = use_signal(|| None::<u8>);
    let mut dragging = use_signal(|| false);
    let popover = use_signal(|| Popover::None);
    // Messaggio a cui si sta rispondendo.
    let reply = use_signal(|| None::<TimelineItem>);
    let me = store
        .client
        .read()
        .as_ref()
        .and_then(|c| c.user_id().map(|u| u.to_string()))
        .unwrap_or_default();

    let drop_rid = room_id.clone();
    let on_drop = move |evt: DragEvent| {
        evt.prevent_default();
        dragging.set(false);
        spawn(upload_files(
            store,
            drop_rid.clone(),
            evt.files(),
            uploading,
            percent,
        ));
    };

    rsx! {
        div {
            class: if dragging() { "chat dragging" } else { "chat" },
            ondragover: move |evt: DragEvent| {
                evt.prevent_default();
                if !dragging() {
                    dragging.set(true);
                }
            },
            ondragleave: move |_| dragging.set(false),
            ondrop: on_drop,
            if dragging() {
                div { class: "drop-overlay",
                    Icon { name: "upload" }
                    strong { "Rilascia per condividere" }
                    span { "I file finiscono nella cartella File → __chat" }
                }
            }
            MessageList { room_id: room_id.clone(), me: me.clone(), popover, reply }
            Composer { room_id: room_id.clone(), me, popover, reply, uploading, percent }
        }
    }
}

/// Elenco dei messaggi. Componente a parte: scrivere nel composer non lo ridisegna.
#[component]
fn MessageList(
    room_id: String,
    me: String,
    popover: Signal<Popover>,
    reply: Signal<Option<TimelineItem>>,
) -> Element {
    let store = use_context::<Store>();
    // Cronologia: se è già in cache (precaricata) si vede subito; si scarica solo se manca
    // o se la sync ha saltato eventi. `spawn_forever`: cambiare stanza a metà non deve
    // lasciare il caricamento segnato come in corso.
    let rid = room_id.clone();
    use_hook(move || dioxus::core::spawn_forever(store.ensure_history(rid, History::Chat)));
    // Risultato della ricerca da raggiungere in questa stanza.
    let jump_rid = room_id.clone();
    use_effect(move || {
        if store
            .jump
            .read()
            .as_ref()
            .is_some_and(|j| j.room_id == jump_rid && j.kind == History::Chat)
        {
            dioxus::core::spawn_forever(crate::ui::search::perform_jump(
                store,
                jump_rid.clone(),
                History::Chat,
            ));
        }
    });
    // Le anteprime le scarica il backend, che così vedrebbe i link: solo nelle stanze
    // sicuramente non cifrate (finché non si sa, niente anteprime).
    let enc_rid = room_id.clone();
    let previews = use_resource(use_reactive!(|enc_rid| async move {
        let Some(client) = store.client.peek().clone() else {
            return false;
        };
        match matrix::room(&client, &enc_rid) {
            Ok(room) => matrix::surely_unencrypted(&room).await,
            Err(_) => false,
        }
    }));
    let previews = previews.read().unwrap_or(false);
    let loaded = store.is_loaded(&room_id, History::Chat);
    let has_older = store.has_older(&room_id, History::Chat);
    let paginating = store
        .paginating
        .read()
        .contains(&(room_id.clone(), History::Chat));
    // Scorrimento infinito: vicino alla cima si carica la pagina precedente. La lista è
    // `column-reverse`, quindi `scrollTop` è 0 in fondo e negativo salendo.
    let older_rid = room_id.clone();
    let on_scroll = move |e: ScrollEvent| {
        let d = e.data();
        let from_top = d.scroll_height() as f64 - d.client_height() as f64 - d.scroll_top().abs();
        if from_top < 400.0 {
            dioxus::core::spawn_forever(store.load_older(older_rid.clone(), History::Chat));
        }
    };

    let (messages, reactions) = {
        let tl = store.timelines.read();
        let all = tl.get(&room_id).map(Vec::as_slice).unwrap_or_default();
        let messages: Vec<TimelineItem> = all
            .iter()
            .filter(|i| matches!(i.kind, ItemKind::Message { .. }))
            .cloned()
            .collect();
        (messages, group_reactions(all, &me))
    };

    // Messaggi citati dalle risposte, cercati tra quelli caricati.
    let by_id: HashMap<&str, &TimelineItem> =
        messages.iter().map(|m| (m.event_id.as_str(), m)).collect();
    // Righe in ordine cronologico: (messaggio, intestazione, separatore del giorno, citato).
    let mut rows = Vec::with_capacity(messages.len());
    let mut prev: Option<&TimelineItem> = None;
    for m in &messages {
        let new_day = prev.is_none_or(|p| day_of(p.ts) != day_of(m.ts));
        let head = new_day
            || prev.is_none_or(|p| p.sender != m.sender || m.ts.saturating_sub(p.ts) > GROUP_MS);
        let quoted = match &m.kind {
            ItemKind::Message {
                reply_to: Some(r), ..
            } => by_id.get(r.as_str()).map(|q| (*q).clone()),
            _ => None,
        };
        rows.push((m.clone(), head, new_day.then(|| format_day(m.ts)), quoted));
        prev = Some(m);
    }
    let rows_empty = rows.is_empty();

    rsx! {
        div { class: "messages", onscroll: on_scroll,
            if !loaded {
                ChatSkeleton {}
            } else if rows_empty {
                EmptyState {
                    icon: "chat",
                    title: "Ancora nessun messaggio",
                    text: "Rompi il ghiaccio: scrivi il primo messaggio della stanza.",
                }
            }
            // La chiave sta sulla radice di ogni iterazione: così un messaggio nuovo
            // aggiunge una riga (con la sua animazione) invece di ricreare tutte le altre.
            // Il transaction id resta uguale tra eco locale ed evento vero: la riga non si
            // ricrea quando il messaggio viene confermato.
            for (m , head , day , quoted) in rows.into_iter().rev() {
                MessageRow {
                    key: "{m.txn.as_deref().unwrap_or(&m.event_id)}",
                    room_id: room_id.clone(),
                    reactions: reactions.get(&m.event_id).cloned(),
                    item: m,
                    head,
                    day,
                    quoted,
                    me: me.clone(),
                    previews,
                    popover,
                    reply,
                }
            }
            // In cima alla lista (che è `column-reverse`): stato della cronologia vecchia.
            if loaded && !rows_empty {
                div { class: "history-head",
                    if paginating {
                        Icon { name: "loader", class: "spin" }
                        span { "Caricamento dei messaggi precedenti…" }
                    } else if has_older {
                        button { r#type: "button", class: "btn ghost sm",
                            onclick: {
                                let rid = room_id.clone();
                                move |_| { dioxus::core::spawn_forever(store.load_older(rid.clone(), History::Chat)); }
                            },
                            "Carica messaggi precedenti"
                        }
                    } else {
                        span { "Inizio della conversazione" }
                    }
                }
            }
        }
    }
}

/// Una riga della chat. Le props si confrontano: le righe che non cambiano non si
/// ridisegnano (né si rifà il markdown) quando arriva un messaggio nuovo.
#[component]
fn MessageRow(
    room_id: String,
    item: TimelineItem,
    head: bool,
    day: Option<String>,
    /// Messaggio citato, se è una risposta a un messaggio caricato.
    quoted: Option<TimelineItem>,
    reactions: Option<Vec<ReactionGroup>>,
    me: String,
    /// Anteprime dei link ammesse (stanza non cifrata).
    previews: bool,
    popover: Signal<Popover>,
    reply: Signal<Option<TimelineItem>>,
) -> Element {
    let store = use_context::<Store>();
    let mut viewer = store.viewer;
    let m = item;
    let ItemKind::Message {
        body,
        mentions,
        room_mention,
        file,
        gif,
        reply_to,
    } = &m.kind
    else {
        return rsx! {};
    };
    let md = (file.is_none() && gif.is_none()).then(|| {
        markdown::render(
            body,
            &mentions
                .iter()
                .map(|u| Highlight {
                    localpart: short_name(u),
                    is_me: *u == me,
                })
                .chain(room_mention.then(|| Highlight {
                    localpart: matrix::ROOM_MENTION.into(),
                    is_me: true,
                }))
                .collect::<Vec<_>>(),
        )
    });
    rsx! {
        div {
            class: if head { "msg-row head" } else { "msg-row" },
            "data-event": "{m.event_id}",
            if let Some(d) = day {
                div { class: "day-divider",
                    span { "{d}" }
                }
            }
            // Riga a tutta larghezza: sfondo al passaggio del mouse e ancora della barra azioni.
            div { class: "msg-line",
                div {
                    class: format!(
                        "msg{}{}{}",
                        if m.sender == me { " mine" } else { "" },
                        match m.delivery {
                            matrix::Delivery::Sent => "",
                            matrix::Delivery::Sending => " sending",
                            matrix::Delivery::Failed { .. } => " failed",
                        },
                        if m.sender != me && (*room_mention || mentions.contains(&me)) { " mentioned" } else { "" },
                    ),
                    div { class: "msg-gutter",
                        if head && m.sender != me {
                            UserAvatar { user_id: m.sender.clone(), size: "sm" }
                        }
                    }
                    div { class: "msg-main",
                        if head {
                            div { class: "msg-head",
                                if m.sender != me {
                                    UserName { user_id: m.sender.clone() }
                                }
                                span { "{format_ts(m.ts)}" }
                            }
                        }
                        if let Some(rid) = reply_to {
                            if let Some(orig) = &quoted {
                                button { r#type: "button", class: "reply-quote", title: "Vai al messaggio",
                                    onclick: {
                                        let rid = rid.clone();
                                        move |_| jump_to(&rid)
                                    },
                                    Icon { name: "reply" }
                                    strong { "{short_name(&orig.sender)}" }
                                    span { "{reply_snippet(&orig.kind)}" }
                                }
                            } else {
                                div { class: "reply-quote missing",
                                    Icon { name: "reply" }
                                    span { "Risposta a un messaggio non caricato" }
                                }
                            }
                        }
                        if let Some(f) = file {
                            div { class: "bubble attachment-bubble", title: "{format_ts(m.ts)}",
                                Attachment { room_id: room_id.clone(), file: f.clone() }
                            }
                        } else if let Some(g) = gif {
                            button {
                                r#type: "button",
                                class: "gif-msg",
                                title: if g.title.is_empty() { "GIF".to_string() } else { g.title.clone() },
                                style: if g.w > 0 && g.h > 0 { format!("--ar: {} / {}; --fit-w: min({}px, calc(var(--frame-max-h) * {} / {}));", g.w, g.h, g.w, g.w, g.h) } else { String::new() },
                                onclick: {
                                    let g = g.clone();
                                    move |_| viewer.set(Some(Viewer {
                                        src: g.url.clone(),
                                        name: if g.title.is_empty() { "GIF".into() } else { g.title.clone() },
                                        original: Some(g.url.clone()),
                                        file: None,
                                    }))
                                },
                                img { src: "{g.url}", alt: "{g.title}", loading: "lazy", referrerpolicy: "no-referrer" }
                                span { class: "gif-badge", "GIF" }
                            }
                        } else {
                            div {
                                class: if emoji::only_emoji(body) { "bubble jumbo" } else { "bubble" },
                                title: "{format_ts(m.ts)}",
                                div { class: "md", dangerous_inner_html: md.unwrap_or_default() }
                            }
                            if let Some(url) = first_link(body).filter(|_| previews) {
                                LinkPreviewCard { url }
                            }
                        }
                        if let Some(groups) = reactions.clone() {
                            Reactions {
                                room_id: room_id.clone(),
                                target: m.event_id.clone(),
                                groups,
                                on_more: {
                                    let id = m.event_id.clone();
                                    move |_| popover.set(Popover::React(id.clone()))
                                },
                            }
                        }
                        if m.delivery != matrix::Delivery::Sent {
                            DeliveryStatus { item: m.clone() }
                        }
                    }
                    // Barra al passaggio del mouse: reazioni rapide e selettore.
                    if m.delivery == matrix::Delivery::Sent && !m.event_id.starts_with('~') {
                        div { class: "msg-actions",
                            button { r#type: "button", class: "msg-action", title: "Rispondi",
                                onclick: {
                                    let m = m.clone();
                                    move |_| {
                                        reply.set(Some(m.clone()));
                                        document::eval(&format!("document.getElementById('{INPUT_ID}')?.focus()"));
                                    }
                                },
                                Icon { name: "reply" }
                            }
                            for q in QUICK_REACTIONS {
                                button { key: "{q}", r#type: "button", class: "msg-action emoji", title: "Reagisci con {q}",
                                    onclick: {
                                        let (rid, target) = (room_id.clone(), m.event_id.clone());
                                        let mine = reactions
                                            .as_ref()
                                            .and_then(|gs| gs.iter().find(|g| g.key == q))
                                            .and_then(|g| g.mine.clone());
                                        move |_| toggle_reaction(store, rid.clone(), target.clone(), q.to_string(), mine.clone())
                                    },
                                    "{q}"
                                }
                            }
                            button { r#type: "button", class: "msg-action", title: "Aggiungi reazione",
                                onclick: {
                                    let id = m.event_id.clone();
                                    move |_| popover.set(Popover::React(id.clone()))
                                },
                                Icon { name: "smile-plus" }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Composer della chat con autocompletamento, emoji, GIF e allegati.
#[component]
fn Composer(
    room_id: String,
    me: String,
    popover: Signal<Popover>,
    reply: Signal<Option<TimelineItem>>,
    uploading: Signal<usize>,
    percent: Signal<Option<u8>>,
) -> Element {
    let store = use_context::<Store>();
    let mut draft = use_signal(String::new);
    let mut sel = use_signal(|| 0usize);
    let mut closed = use_signal(|| false);
    let mut popover = popover;
    let mut reply = reply;

    let in_call = use_memo(move || store.call.read().ready_room().is_some());

    // Membri della stanza, per l'autocompletamento delle menzioni.
    let rid = room_id.clone();
    let members = use_resource(move || {
        let rid = rid.clone();
        async move {
            let room = matrix::room(&store.client(), &rid).ok()?;
            matrix::members(&room).await.ok()
        }
    });
    // Permesso di menzionare tutta la stanza (`@room`).
    let rid = room_id.clone();
    let can_room = use_resource(move || {
        let rid = rid.clone();
        async move {
            let room = matrix::room(&store.client(), &rid).ok()?;
            Some(matrix::can_mention_room(&room).await)
        }
    });
    let can_room = can_room.read().flatten().unwrap_or(false);
    let bot = store
        .api
        .read()
        .as_ref()
        .and_then(|a| a.service_user_id())
        .unwrap_or_default();
    let gifs_enabled = store.api.read().as_ref().is_some_and(|a| a.gifs_enabled());

    let suggestions: Vec<MemberInfo> = match mention_query(&draft()) {
        Some(q) if !closed() => {
            let q = q.to_lowercase();
            // `@room` in cima, se permesso: «Tutta la stanza».
            let everyone = MemberInfo {
                user_id: format!("@{}:", matrix::ROOM_MENTION),
                name: ROOM_LABEL.into(),
                power: 0,
            };
            let room_match =
                can_room && (matrix::ROOM_MENTION.starts_with(&q) || "tutti".starts_with(&q));
            room_match
                .then_some(everyone)
                .into_iter()
                .chain(
                    members
                        .read()
                        .clone()
                        .flatten()
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|m| m.user_id != bot && m.user_id != me)
                        .filter(|m| {
                            short_name(&m.user_id).to_lowercase().contains(&q)
                                || m.name.to_lowercase().contains(&q)
                        }),
                )
                .take(MAX_SUGGESTIONS)
                .collect()
        }
        _ => Vec::new(),
    };
    // `:codice` → emoji (solo se non c'è già l'elenco delle menzioni).
    let emoji_sugg: Vec<(String, String)> = match emoji::shortcode_query(&draft()) {
        Some(q) if !closed() && suggestions.is_empty() => emoji::shortcode_suggestions(q),
        _ => Vec::new(),
    };
    // `/comando` a inizio messaggio.
    let can = commands::Available {
        ai: store.api.read().as_ref().is_some_and(|a| a.ai_enabled()),
        // `use_memo`: lo stato della chiamata cambia di continuo (chi parla, ping).
        in_call: in_call(),
    };
    let cmd_sugg = if closed() {
        Vec::new()
    } else {
        commands::suggestions(&draft(), can)
    };
    let generating = store
        .generating
        .read()
        .iter()
        .rfind(|(r, _)| *r == room_id)
        .map(|(_, label)| *label);
    let n_sugg = suggestions.len().max(emoji_sugg.len()).max(cmd_sugg.len());
    let sel_idx = sel().min(n_sugg.saturating_sub(1));

    let send_rid = room_id.clone();
    let send = use_callback(move |_: ()| {
        let typed = draft().trim().to_string();
        if typed.is_empty() {
            return;
        }
        let rid = send_rid.clone();
        let text = match commands::parse(&typed, can) {
            Ok(Input::Text(t)) => emoji::replace_shortcodes(&t),
            Ok(Input::Dice(faces)) => commands::roll(faces),
            Ok(Input::Ai(job)) => {
                set_draft(draft, String::new());
                // Dura secondi e costa: non si interrompe cambiando stanza.
                dioxus::core::spawn_forever(async move {
                    let ok = commands::run(store, &rid, &job).await;
                    // Non riuscito: il comando torna nel composer, se è ancora aperto e vuoto.
                    if !ok && draft.try_peek().is_ok_and(|d| d.trim().is_empty()) {
                        set_draft(draft, typed);
                    }
                });
                return;
            }
            Err(e) => {
                store.set_error(e);
                return;
            }
        };
        set_draft(draft, String::new());
        let list = members.read().clone().flatten().unwrap_or_default();
        let to = reply.take();
        spawn(async move {
            if let Some(room) = store.report(matrix::room(&store.client(), &rid)) {
                let target = to
                    .as_ref()
                    .map(|m| (m.event_id.as_str(), m.sender.as_str()));
                let sent =
                    store.report(matrix::send_text(&room, &text, &list, can_room, target).await);
                // Invio fallito (rete assente): testo e risposta tornano nel composer.
                if sent.is_none() && draft.peek().trim().is_empty() {
                    set_draft(draft, typed);
                    if reply.peek().is_none() {
                        reply.set(to);
                    }
                }
            }
        });
    });

    let up_rid = room_id.clone();
    let on_attach = move |evt: FormEvent| {
        spawn(upload_files(
            store,
            up_rid.clone(),
            evt.files(),
            uploading,
            percent,
        ));
    };

    // Immagini (e file) incollati nel composer: la pagina li legge dagli appunti e li
    // manda qui in base64; si caricano come quelli trascinati. Ogni composer ha il suo
    // gettone, perché ce ne possono essere due aperti (stanza e chat della chiamata).
    let paste_token = use_hook(|| format!("p{}", crate::net::now_ms()));
    let paste_rid = room_id.clone();
    let token = paste_token.clone();
    use_hook(move || {
        let rid = paste_rid.clone();
        let token = token.clone();
        spawn(async move {
            let native = cfg!(all(feature = "desktop", target_os = "linux"));
            let mut ev = document::eval(&format!(
                r#"const token = {token:?};
if (!window.__faxPaste) {{
  window.__faxPaste = {{}};
  document.addEventListener("paste", async (e) => {{
    const t = e.target && e.target.closest ? e.target.closest("[data-paste]") : null;
    const send = t && window.__faxPaste[t.dataset.paste];
    if (!send) return;
    const files = [...((e.clipboardData && e.clipboardData.items) || [])]
      .filter((i) => i.kind === "file").map((i) => i.getAsFile()).filter(Boolean);
    const d = new Date(), p = (n) => String(n).padStart(2, "0");
    const stamp = `${{d.getFullYear()}}-${{p(d.getMonth() + 1)}}-${{p(d.getDate())}} ${{p(d.getHours())}}.${{p(d.getMinutes())}}.${{p(d.getSeconds())}}`;
    if (!files.length) {{
      // WebKitGTK non passa le immagini: senza file né testo le legge l'app dagli appunti.
      if ({native} && !(e.clipboardData && e.clipboardData.getData("text/plain"))) send({{ native: true, stamp }});
      return;
    }}
    e.preventDefault();
    for (const f of files) {{
      const buf = new Uint8Array(await f.arrayBuffer());
      let bin = "";
      for (let i = 0; i < buf.length; i += 0x8000) bin += String.fromCharCode.apply(null, buf.subarray(i, i + 0x8000));
      send({{ name: f.name || "", type: f.type || "", stamp, data: btoa(bin) }});
    }}
  }}, true);
}}
window.__faxPaste[token] = (d) => dioxus.send(d);
await new Promise(() => {{}});"#
            ));
            while let Ok(v) = ev.recv::<serde_json::Value>().await {
                use base64::Engine;
                let (ty, bytes) = if v["native"].as_bool() == Some(true) {
                    let Some(png) = native_clipboard_image().await else {
                        continue;
                    };
                    ("image/png".to_string(), png)
                } else {
                    let Ok(bytes) = base64::engine::general_purpose::STANDARD
                        .decode(v["data"].as_str().unwrap_or_default())
                    else {
                        continue;
                    };
                    (v["type"].as_str().unwrap_or_default().to_string(), bytes)
                };
                let name = pasted_name(
                    v["name"].as_str().unwrap_or_default(),
                    &ty,
                    v["stamp"].as_str().unwrap_or("incollata"),
                );
                let file = Upload::Bytes {
                    name,
                    content_type: (!ty.is_empty()).then_some(ty),
                    bytes,
                };
                spawn(upload_all(
                    store,
                    rid.clone(),
                    vec![file],
                    uploading,
                    percent,
                ));
            }
        });
    });
    let drop_token = paste_token.clone();
    use_drop(move || {
        document::eval(&format!(
            "window.__faxPaste && delete window.__faxPaste[{drop_token:?}]"
        ));
    });

    let gif_rid = room_id.clone();
    let on_gif = move |g: shared::Gif| {
        popover.set(Popover::None);
        let rid = gif_rid.clone();
        // Il selettore si chiude: il task non deve dipendere dal suo componente.
        dioxus::core::spawn_forever(async move {
            if let Some(room) = store.report(matrix::room(&store.client(), &rid)) {
                let gif = ChatGif {
                    url: g.url,
                    w: g.width,
                    h: g.height,
                    title: g.title,
                };
                store.report(matrix::send_gif(&room, &gif).await);
            }
        });
    };

    // Reazione scelta dal selettore: se c'è già la propria, la si ritira (come su Discord).
    let react_rid = room_id.clone();
    let react_me = me.clone();
    let on_react = move |key: String| {
        let Popover::React(target) = popover() else {
            return;
        };
        popover.set(Popover::None);
        let mine = {
            let tl = store.timelines.peek();
            let all = tl.get(&react_rid).map(Vec::as_slice).unwrap_or_default();
            group_reactions(all, &react_me)
                .get(&target)
                .and_then(|gs| gs.iter().find(|g| g.key == key))
                .and_then(|g| g.mine.clone())
        };
        toggle_reaction(store, react_rid.clone(), target, key, mine);
    };

    let key_sugg = suggestions.clone();
    let key_emoji = emoji_sugg.clone();
    let key_cmd: Vec<&str> = cmd_sugg.iter().map(|c| c.name).collect();
    let on_key = move |e: KeyboardEvent| {
        let n = key_sugg.len().max(key_emoji.len()).max(key_cmd.len());
        match e.key() {
            Key::ArrowDown if n > 0 => {
                e.prevent_default();
                sel.set((sel_idx + 1) % n);
            }
            Key::ArrowUp if n > 0 => {
                e.prevent_default();
                sel.set((sel_idx + n - 1) % n);
            }
            Key::Enter | Key::Tab if !key_sugg.is_empty() => {
                e.prevent_default();
                let lp = short_name(&key_sugg[sel_idx].user_id);
                set_draft(draft, apply_mention(&draft(), &lp));
                sel.set(0);
            }
            Key::Enter | Key::Tab if !key_emoji.is_empty() => {
                e.prevent_default();
                let em = &key_emoji[sel_idx].0;
                emoji::remember(em);
                set_draft(draft, emoji::apply_shortcode(&draft(), em));
                sel.set(0);
            }
            Key::Enter | Key::Tab if !key_cmd.is_empty() => {
                e.prevent_default();
                set_draft(draft, format!("/{} ", key_cmd[sel_idx]));
                sel.set(0);
            }
            Key::Escape if n > 0 => closed.set(true),
            Key::Escape if reply.peek().is_some() => reply.set(None),
            Key::Enter if !e.modifiers().shift() => {
                e.prevent_default();
                send.call(());
            }
            _ => {}
        }
    };

    let pop = popover();
    rsx! {
        div { class: "composer-wrap",
            if pop != Popover::None {
                div { class: "popover-backdrop", onclick: move |_| popover.set(Popover::None) }
                div { class: "chat-popover",
                    match pop.clone() {
                        Popover::Emoji => rsx! {
                            EmojiPicker {
                                on_pick: move |e: String| {
                                    popover.set(Popover::None);
                                    insert_at_cursor(&e);
                                },
                                on_close: move |_| popover.set(Popover::None),
                            }
                        },
                        Popover::React(_) => rsx! {
                            EmojiPicker {
                                title: "Reagisci",
                                on_pick: on_react.clone(),
                                on_close: move |_| popover.set(Popover::None),
                            }
                        },
                        Popover::Gif => rsx! {
                            GifPicker { on_pick: on_gif.clone(), on_close: move |_| popover.set(Popover::None) }
                        },
                        Popover::None => rsx! {},
                    }
                }
            }
            if !suggestions.is_empty() {
                ul { class: "mention-list", role: "listbox",
                    for (i , s) in suggestions.into_iter().enumerate() {
                        li {
                            key: "{s.user_id}",
                            class: if i == sel_idx { "active" } else { "" },
                            onmousedown: {
                                let lp = short_name(&s.user_id);
                                move |e: MouseEvent| {
                                    e.prevent_default();
                                    set_draft(draft, apply_mention(&draft(), &lp));
                                    sel.set(0);
                                }
                            },
                            Avatar {
                                seed: s.user_id.clone(),
                                label: s.name.clone(),
                                size: "xs",
                            }
                            strong { "{s.name}" }
                            span { class: "muted small", "@{short_name(&s.user_id)}" }
                        }
                    }
                }
            } else if !emoji_sugg.is_empty() {
                ul { class: "mention-list", role: "listbox",
                    for (i , (em , code)) in emoji_sugg.into_iter().enumerate() {
                        li {
                            key: "{code}",
                            class: if i == sel_idx { "active" } else { "" },
                            onmousedown: {
                                let em = em.clone();
                                move |e: MouseEvent| {
                                    e.prevent_default();
                                    emoji::remember(&em);
                                    set_draft(draft, emoji::apply_shortcode(&draft(), &em));
                                    sel.set(0);
                                }
                            },
                            span { class: "sugg-emoji", "{em}" }
                            strong { ":{code}:" }
                        }
                    }
                }
            } else if !cmd_sugg.is_empty() {
                ul { class: "mention-list", role: "listbox",
                    for (i , c) in cmd_sugg.into_iter().enumerate() {
                        li {
                            key: "{c.name}",
                            class: if i == sel_idx { "active" } else { "" },
                            onmousedown: move |e: MouseEvent| {
                                e.prevent_default();
                                set_draft(draft, format!("/{} ", c.name));
                                sel.set(0);
                            },
                            strong { "/{c.name}" }
                            span { class: "muted small", "{c.args} · {c.help}" }
                        }
                    }
                }
            }
            if let Some(r) = reply() {
                div { class: "reply-bar",
                    Icon { name: "reply" }
                    span { class: "reply-bar-text",
                        "Rispondi a "
                        strong { if r.sender == me { "te stesso" } else { "{short_name(&r.sender)}" } }
                        span { class: "muted", " · {reply_snippet(&r.kind)}" }
                    }
                    button { r#type: "button", class: "icon-btn ghost sm", title: "Annulla risposta (Esc)",
                        onclick: move |_| reply.set(None),
                        Icon { name: "x" }
                    }
                }
            }
            if let Some(p) = percent() {
                div { class: "upload-progress", role: "progressbar", aria_valuenow: "{p}",
                    div { class: "upload-progress-bar", style: "width: {p}%" }
                    span { "Caricamento di {uploading} file… {p}%" }
                }
            }
            form {
                class: "composer",
                onsubmit: move |evt: FormEvent| {
                    evt.prevent_default();
                    send.call(());
                },
                label {
                    class: "icon-btn ghost",
                    title: "Condividi file (o trascinali nella chat; finiscono in File → __chat)",
                    if uploading() > 0 {
                        Icon { name: "loader", class: "spin" }
                    } else {
                        Icon { name: "upload" }
                    }
                    input {
                        r#type: "file",
                        multiple: true,
                        class: "sr-only",
                        onchange: on_attach,
                    }
                }
                textarea {
                    id: INPUT_ID,
                    class: "composer-input",
                    "data-paste": "{paste_token}",
                    rows: 1,
                    placeholder: "Scrivi un messaggio…",
                    oninput: move |e| {
                        draft.set(e.value());
                        if *closed.peek() {
                            closed.set(false);
                        }
                    },
                    onkeydown: on_key,
                }
                if gifs_enabled {
                    button {
                        r#type: "button",
                        class: if pop == Popover::Gif { "icon-btn ghost gif-toggle active" } else { "icon-btn ghost gif-toggle" },
                        title: "GIF",
                        onclick: move |_| popover.set(if popover() == Popover::Gif { Popover::None } else { Popover::Gif }),
                        "GIF"
                    }
                }
                button {
                    r#type: "button",
                    class: if pop == Popover::Emoji { "icon-btn ghost active" } else { "icon-btn ghost" },
                    title: "Emoji",
                    onclick: move |_| popover.set(if popover() == Popover::Emoji { Popover::None } else { Popover::Emoji }),
                    Icon { name: "smile" }
                }
                button {
                    r#type: "submit",
                    class: "icon-btn primary",
                    title: "Invia (Invio)",
                    disabled: draft().trim().is_empty(),
                    Icon { name: "send" }
                }
            }
            div { class: "composer-hint",
                if uploading() > 0 && percent().is_none() {
                    span { class: "composer-upload", "Caricamento di {uploading} file…" }
                }
                if let Some(label) = generating {
                    span { class: "composer-upload",
                        Icon { name: "loader", class: "spin" }
                        " {label}"
                    }
                }
                span { kbd { "Invio" } " per inviare" }
                span { kbd { "Maiusc" } "+" kbd { "Invio" } " per andare a capo" }
                span { "markdown e " code { "codice" } }
                span { kbd { "@" } " per menzionare" }
                span { kbd { ":" } " per le emoji" }
                span { kbd { "/" } " per i comandi" }
            }
        }
    }
}

/// Reazioni sotto un messaggio: emoji, conteggio e chi ha reagito (al passaggio del mouse).
/// Un clic aggiunge o ritira la propria reazione.
#[component]
fn Reactions(
    room_id: String,
    target: String,
    groups: Vec<ReactionGroup>,
    on_more: EventHandler<()>,
) -> Element {
    let store = use_context::<Store>();
    let names = |users: &[String]| -> String {
        let list: Vec<String> = users.iter().map(|u| short_name(u)).collect();
        match list.len() {
            0 => String::new(),
            1..=8 => list.join(", "),
            n => format!("{} e altri {}", list[..8].join(", "), n - 8),
        }
    };
    rsx! {
        div { class: "reactions",
            for g in groups {
                button {
                    key: "{g.key}",
                    r#type: "button",
                    class: if g.mine.is_some() { "reaction mine" } else { "reaction" },
                    title: "{names(&g.users)} · {g.key}",
                    onclick: {
                        let (rid, target, key, mine) = (room_id.clone(), target.clone(), g.key.clone(), g.mine.clone());
                        move |_| toggle_reaction(store, rid.clone(), target.clone(), key.clone(), mine.clone())
                    },
                    span { class: "reaction-emoji", "{g.key}" }
                    span { class: "reaction-count", "{g.users.len()}" }
                }
            }
            button { r#type: "button", class: "reaction add", title: "Aggiungi reazione",
                onclick: move |_| on_more.call(()),
                Icon { name: "smile-plus" }
            }
        }
    }
}

/// Anteprima di una pagina web linkata nel messaggio (titolo, descrizione, immagine).
#[component]
fn LinkPreviewCard(url: String) -> Element {
    let store = use_context::<Store>();
    let mut broken = use_signal(|| false);
    let Some(p) = store.link_preview(&url) else {
        return rsx! {};
    };
    // Link diretto a un'immagine: si mostra l'immagine, che si apre nel visualizzatore.
    if p.is_image {
        if broken() {
            return rsx! {};
        }
        let src = p.image.clone().unwrap_or_else(|| p.url.clone());
        let name = p.title.clone().unwrap_or_else(|| "Immagine".into());
        let mut viewer = store.viewer;
        let (vsrc, vname) = (src.clone(), name.clone());
        return rsx! {
            button {
                r#type: "button",
                class: "link-image",
                title: "{name}",
                onclick: move |_| viewer.set(Some(Viewer {
                    src: vsrc.clone(),
                    name: vname.clone(),
                    original: Some(vsrc.clone()),
                    file: None,
                })),
                img {
                    src: "{src}",
                    alt: "{name}",
                    loading: "lazy",
                    referrerpolicy: "no-referrer",
                    oncontextmenu: move |e| open_image_menu(store, &e, &src, &name, None),
                    onerror: move |_| broken.set(true),
                }
            }
        };
    }
    let href = p.url.clone();
    rsx! {
        a {
            class: "link-preview",
            href: "{p.url}",
            target: "_blank",
            rel: "noopener noreferrer",
            onclick: move |e: MouseEvent| {
                e.prevent_default();
                open_url(&href);
            },
            div { class: "lp-text",
                if let Some(site) = &p.site_name { span { class: "lp-site", "{site}" } }
                if let Some(title) = &p.title { strong { class: "lp-title", "{title}" } }
                if let Some(desc) = &p.description { p { class: "lp-desc", "{desc}" } }
            }
            if let Some(img) = p.image.clone().filter(|_| !broken()) {
                img {
                    class: "lp-image",
                    src: "{img}",
                    alt: "",
                    loading: "lazy",
                    referrerpolicy: "no-referrer",
                    oncontextmenu: {
                        let (img, name) = (img.clone(), p.title.clone().unwrap_or_else(|| "Immagine".into()));
                        move |e| open_image_menu(store, &e, &img, &name, None)
                    },
                    onerror: move |_| broken.set(true),
                }
            }
        }
    }
}

/// Immagine aperta a tutto schermo (stato globale: [`Store::viewer`]).
#[derive(Clone, Debug, PartialEq)]
pub struct Viewer {
    pub src: String,
    pub name: String,
    /// URL da aprire con «Apri originale».
    pub original: Option<String>,
    /// File della stanza (stanza, percorso), per «Scarica».
    pub file: Option<(String, String)>,
}

/// Menu contestuale di un'immagine (clic destro): stato globale, [`Store::image_menu`].
#[derive(Clone, Debug, PartialEq)]
pub struct ImageMenu {
    pub x: f64,
    pub y: f64,
    /// Immagine mostrata (anche solo l'anteprima ridotta).
    pub src: String,
    pub name: String,
    /// File della stanza (stanza, percorso): si copia e si scarica l'originale.
    pub file: Option<(String, String)>,
}

/// Apre il menu dell'immagine al posto di quello della webview.
pub(crate) fn open_image_menu(
    mut store: Store,
    e: &MouseEvent,
    src: &str,
    name: &str,
    file: Option<(String, String)>,
) {
    e.prevent_default();
    e.stop_propagation();
    let p = e.client_coordinates();
    store.image_menu.set(Some(ImageMenu {
        x: p.x,
        y: p.y,
        src: src.to_string(),
        name: name.to_string(),
        file,
    }));
}

/// URL dell'immagine a piena risoluzione: per i file della stanza l'originale, non l'anteprima.
async fn full_image_url(store: Store, m: &ImageMenu) -> Option<String> {
    match &m.file {
        Some((rid, path)) => store.media_url(rid, path, false).await,
        None => Some(m.src.clone()),
    }
}

/// Menu «Copia immagine» / «Scarica immagine», montato nella radice della shell (sta
/// anche sopra il visualizzatore a tutto schermo).
#[component]
pub fn ImageContextMenu() -> Element {
    let mut store = use_context::<Store>();
    let Some(m) = store.image_menu.read().clone() else {
        return rsx! {};
    };
    let mut close = move || store.image_menu.set(None);
    let style = format!(
        "left: min({}px, calc(100vw - 15rem)); top: max(.5rem, min({}px, calc(100vh - 11rem)));",
        m.x, m.y
    );
    let (copy, download) = (m.clone(), m.clone());
    let external = m.file.is_none().then(|| m.src.clone());
    rsx! {
        div { class: "menu-backdrop over-lightbox",
            onclick: move |_| close(),
            oncontextmenu: move |e| { e.prevent_default(); close(); },
        }
        div { class: "context-menu over-lightbox", role: "menu", style: "{style}",
            onkeydown: move |e: KeyboardEvent| if e.key() == Key::Escape { close() },
            div { class: "context-menu-head",
                img { class: "image-menu-thumb", src: "{m.src}", alt: "", referrerpolicy: "no-referrer" }
                span { class: "list-meta",
                    strong { class: "truncate", "{m.name}" }
                    span { "Immagine" }
                }
            }
            button { r#type: "button", class: "menu-item", role: "menuitem",
                onmounted: move |e| async move { let _ = e.set_focus(true).await; },
                onclick: move |_| {
                    close();
                    let m = copy.clone();
                    // Il menu si smonta chiudendosi: il task non deve dipendere da lui.
                    dioxus::core::spawn_forever(async move {
                        let ok = match full_image_url(store, &m).await {
                            Some(url) => copy_image(&url).await,
                            None => false,
                        };
                        if !ok {
                            store.error.set(Some("Non è stato possibile copiare l'immagine negli appunti.".into()));
                        }
                    });
                },
                Icon { name: "copy" } "Copia immagine"
            }
            button { r#type: "button", class: "menu-item", role: "menuitem",
                onclick: move |_| {
                    close();
                    let m = download.clone();
                    dioxus::core::spawn_forever(async move {
                        let url = match &m.file {
                            // Come «Scarica» nei file: URL che scarica invece di aprire.
                            Some((rid, path)) => store.report(store.api().download_url(rid, path, false).await),
                            None => Some(m.src.clone()),
                        };
                        if let Some(u) = url {
                            open_url(&u);
                        }
                    });
                },
                Icon { name: "download" } "Scarica immagine"
            }
            if let Some(url) = external {
                button { r#type: "button", class: "menu-item", role: "menuitem",
                    onclick: move |_| {
                        close();
                        let url = url.clone();
                        dioxus::core::spawn_forever(async move {
                            if !crate::ui::copy_text(&url).await {
                                store.error.set(Some("Non è stato possibile copiare l'indirizzo.".into()));
                            }
                        });
                    },
                    Icon { name: "link" } "Copia indirizzo dell'immagine"
                }
            }
        }
    }
}

/// Copia negli appunti l'immagine all'URL `src`. Sul desktop e su mobile la scarica l'app
/// (niente CORS); sul desktop Linux la mette negli appunti GTK, altrove la pagina la scrive
/// in PNG con `navigator.clipboard.write`.
async fn copy_image(src: &str) -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    {
        use base64::Engine;
        let bytes = match fetch_image(src).await {
            Ok(b) => b,
            Err(e) => {
                tracing::warn!("copia dell'immagine {src}: {e}");
                return false;
            }
        };
        #[cfg(all(feature = "desktop", target_os = "linux"))]
        if crate::webview::set_clipboard_image(&bytes) {
            return true;
        }
        let data = base64::engine::general_purpose::STANDARD.encode(&bytes);
        page_copy_image("", &data).await
    }
    #[cfg(target_arch = "wasm32")]
    {
        page_copy_image(src, "").await
    }
}

#[cfg(not(target_arch = "wasm32"))]
async fn fetch_image(src: &str) -> anyhow::Result<Vec<u8>> {
    let resp = crate::api::http_client()
        .get(src)
        .send()
        .await?
        .error_for_status()?;
    Ok(resp.bytes().await?.to_vec())
}

/// Scrive l'immagine negli appunti dalla pagina: da `data` (base64) se c'è, altrimenti
/// scaricando `src`. Gli appunti accettano solo PNG, quindi gli altri formati passano da
/// un canvas.
async fn page_copy_image(src: &str, data: &str) -> bool {
    let (src, data) = (
        serde_json::to_string(src).unwrap_or_default(),
        serde_json::to_string(data).unwrap_or_default(),
    );
    let code = format!(
        r#"const src = {src}, data = {data};
try {{
  const png = (async () => {{
    let b;
    if (data) {{
      const bin = atob(data), u = new Uint8Array(bin.length);
      for (let i = 0; i < bin.length; i++) u[i] = bin.charCodeAt(i);
      b = new Blob([u]);
    }} else {{
      const r = await fetch(src, {{ referrerPolicy: "no-referrer" }});
      if (!r.ok) throw new Error("HTTP " + r.status);
      b = await r.blob();
    }}
    if (b.type === "image/png") return b;
    const bmp = await createImageBitmap(b);
    const c = document.createElement("canvas");
    c.width = bmp.width; c.height = bmp.height;
    c.getContext("2d").drawImage(bmp, 0, 0);
    return await new Promise((ok, ko) => c.toBlob((x) => (x ? ok(x) : ko(new Error("toBlob"))), "image/png"));
  }})();
  png.catch(() => {{}});
  await navigator.clipboard.write([new ClipboardItem({{ "image/png": png }})]);
  return true;
}} catch (e) {{
  console.warn("copia dell'immagine", e);
  return false;
}}"#
    );
    document::eval(&code)
        .await
        .ok()
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

/// Visualizzatore globale, montato nella radice della shell: così copre tutta la finestra
/// (un `position: fixed` dentro un elemento animato con `transform` resterebbe chiuso lì).
#[component]
pub fn ImageViewer() -> Element {
    let store = use_context::<Store>();
    let mut viewer = store.viewer;
    let Some(v) = viewer() else {
        return rsx! {};
    };
    let download = v.file.clone().map(|(rid, path)| {
        EventHandler::new(move |_: ()| {
            let (rid, path) = (rid.clone(), path.clone());
            spawn(async move {
                if let Some(url) = store.report(store.api().download_url(&rid, &path, false).await)
                {
                    open_url(&url);
                }
            });
        })
    });
    rsx! {
        Lightbox {
            src: v.src,
            name: v.name,
            original: v.original,
            file: v.file,
            on_download: download,
            on_close: move |_| viewer.set(None),
        }
    }
}

/// Immagine a tutto schermo sopra l'app (come su Discord). Si chiude con Esc, con la X o
/// facendo clic fuori dall'immagine.
#[component]
pub(crate) fn Lightbox(
    src: String,
    name: String,
    /// URL da aprire con «Apri originale».
    #[props(default)]
    original: Option<String>,
    /// File della stanza (stanza, percorso), per copiare e scaricare l'originale.
    #[props(default)]
    file: Option<(String, String)>,
    #[props(default)] on_download: Option<EventHandler<()>>,
    on_close: EventHandler<()>,
) -> Element {
    let store = use_context::<Store>();
    let (menu_src, menu_name) = (src.clone(), name.clone());
    rsx! {
        div { class: "lightbox", role: "dialog", aria_label: "{name}",
            onclick: move |_| on_close.call(()),
            onkeydown: move |e: KeyboardEvent| if e.key() == Key::Escape { on_close.call(()) },
            div { class: "lightbox-bar", onclick: move |e| e.stop_propagation(),
                span { class: "lightbox-name truncate", "{name}" }
                if let Some(u) = original.clone() {
                    button { r#type: "button", class: "lightbox-btn", title: "Apri l'originale",
                        onclick: move |_| open_url(&u), Icon { name: "external-link" } }
                }
                if let Some(d) = on_download {
                    button { r#type: "button", class: "lightbox-btn", title: "Scarica",
                        onclick: move |_| d.call(()), Icon { name: "download" } }
                }
                button { r#type: "button", class: "lightbox-btn", title: "Chiudi (Esc)",
                    onmounted: move |e| async move { let _ = e.set_focus(true).await; },
                    onclick: move |_| on_close.call(()), Icon { name: "x" } }
            }
            img { class: "lightbox-img", src: "{src}", alt: "{name}", referrerpolicy: "no-referrer",
                onclick: move |e| e.stop_propagation(),
                oncontextmenu: move |e| open_image_menu(store, &e, &menu_src, &menu_name, file.clone()) }
        }
    }
}

/// Segnaposto dei messaggi mentre arriva la cronologia (la lista è `column-reverse`).
#[component]
pub(crate) fn ChatSkeleton() -> Element {
    // (mio, larghezze delle bolle in rem)
    const ROWS: [(bool, &[u8]); 5] = [
        (false, &[14, 9]),
        (true, &[11]),
        (false, &[18]),
        (true, &[8, 13]),
        (false, &[12, 16]),
    ];
    rsx! {
        div { class: "chat-skeleton", aria_busy: "true", aria_label: "Caricamento dei messaggi",
            for (i , (mine , widths)) in ROWS.iter().enumerate() {
                div { key: "{i}", class: if *mine { "sk-msg mine" } else { "sk-msg" },
                    if !mine { span { class: "skeleton circle sm" } }
                    div { class: "sk-bubbles",
                        for (j , w) in widths.iter().enumerate() {
                            span { key: "{j}", class: "skeleton sk-bubble", style: "width: min({w}rem, 70vw)" }
                        }
                    }
                }
            }
        }
    }
}

/// File condiviso in chat: immagini, video e audio si vedono/riproducono qui.
#[component]
pub(crate) fn Attachment(room_id: String, file: ChatFile) -> Element {
    let store = use_context::<Store>();
    let media = file.media();
    let mut retried = use_signal(|| false);
    // Immagine aperta a tutto schermo: si mostra subito l'anteprima, poi l'originale.
    let mut viewer = store.viewer;

    let (rid, path) = (room_id.clone(), file.path.clone());
    // Anteprima ridotta, se esiste: costa molta meno banda dell'originale.
    let thumb = file.thumb.clone();
    let mut src = use_resource(move || {
        let (rid, path, thumb) = (rid.clone(), path.clone(), thumb.clone());
        async move {
            media?;
            // Dopo un errore (URL scaduto o anteprima mancante) si chiede un URL nuovo
            // dell'originale.
            let retry = *retried.peek();
            let p = if retry { path } else { thumb.unwrap_or(path) };
            store.media_url(&rid, &p, retry).await
        }
    });
    // Gli URL presigned scadono: al primo errore di caricamento ne chiede uno nuovo.
    let mut on_error = move || {
        if !*retried.peek() {
            retried.set(true);
            src.restart();
        }
    };

    let (rid, path) = (room_id.clone(), file.path.clone());
    let download = move || {
        let (rid, path) = (rid.clone(), path.clone());
        async move {
            if let Some(url) = store.report(store.api().download_url(&rid, &path, false).await) {
                open_url(&url);
            }
        }
    };

    let url = src.read().clone().flatten();
    let pending = src.read().is_none();
    let (kind_class, icon) = match media {
        Some(MediaKind::Image) => ("k-img", "file"),
        Some(_) => ("k-media", "video"),
        None => ("k-other", "file"),
    };
    let ext = file
        .name
        .rsplit_once('.')
        .map(|(_, e)| e.to_uppercase())
        .filter(|e| e.len() <= 4)
        .unwrap_or_default();

    // Riquadro a dimensione fissa: riserva lo spazio prima che il media arrivi, così la
    // chat non salta. Con le dimensioni note usa le proporzioni vere, senza ingrandire.
    let frame_style = match (file.w, file.h) {
        (Some(w), Some(h)) if w > 0 && h > 0 => {
            format!("--ar: {w} / {h}; --fit-w: min({w}px, calc(var(--frame-max-h) * {w} / {h}));")
        }
        _ => String::new(),
    };
    let frame_class = match media {
        Some(MediaKind::Video) => "media-frame video",
        _ => "media-frame",
    };

    rsx! {
        div { class: "attachment",
            match (media, url) {
                (Some(MediaKind::Audio), Some(u)) => rsx! {
                    audio {
                        src: "{u}",
                        controls: true,
                        preload: "metadata",
                        onerror: move |_| on_error(),
                    }
                },
                (Some(MediaKind::Audio), None) => rsx! {
                    div { class: "attachment-note",
                        if pending { "Caricamento anteprima…" } else { "Anteprima non disponibile" }
                    }
                },
                (Some(kind), u) => rsx! {
                    div {
                        class: if pending { "{frame_class} skeleton" } else { "{frame_class}" },
                        style: "{frame_style}",
                        match (kind, u) {
                            (MediaKind::Image, Some(u)) => rsx! {
                                img {
                                    src: "{u}",
                                    alt: "{file.name}",
                                    loading: "lazy",
                                    onclick: {
                                        let (rid, path) = (room_id.clone(), file.path.clone());
                                        let (name, thumb) = (file.name.clone(), u.clone());
                                        move |_| {
                                            viewer.set(Some(Viewer {
                                                src: thumb.clone(),
                                                name: name.clone(),
                                                original: None,
                                                file: Some((rid.clone(), path.clone())),
                                            }));
                                            let (rid, path) = (rid.clone(), path.clone());
                                            async move {
                                                // Subito l'anteprima, poi l'originale.
                                                if let Some(full) = store.media_url(&rid, &path, false).await {
                                                    let mut v = viewer.write();
                                                    if let Some(cur) = v.as_mut().filter(|c| c.file.as_ref().is_some_and(|f| f.1 == path)) {
                                                        cur.src = full.clone();
                                                        cur.original = Some(full);
                                                    }
                                                }
                                            }
                                        }
                                    },
                                    oncontextmenu: {
                                        let (u, name) = (u.clone(), file.name.clone());
                                        let target = Some((room_id.clone(), file.path.clone()));
                                        move |e| open_image_menu(store, &e, &u, &name, target.clone())
                                    },
                                    onerror: move |_| on_error(),
                                }
                            },
                            (_, Some(u)) => rsx! {
                                video {
                                    src: "{u}",
                                    controls: true,
                                    preload: "metadata",
                                    onerror: move |_| on_error(),
                                }
                            },
                            (_, None) if !pending => rsx! {
                                div { class: "attachment-note", "Anteprima non disponibile" }
                            },
                            _ => rsx! {},
                        }
                    }
                },
                _ => rsx! {},
            }
            div { class: "attachment-foot",
                span { class: "file-icon {kind_class}",
                    if ext.is_empty() {
                        Icon { name: icon }
                    } else {
                        span { class: "file-ext", "{ext}" }
                    }
                }
                div { class: "attachment-meta",
                    span { class: "attachment-name", "{file.name}" }
                    span { class: "attachment-size", "{human_size(file.size)}" }
                }
                button {
                    class: "icon-btn ghost sm",
                    title: "Scarica",
                    onclick: move |_| { spawn(download()); },
                    Icon { name: "download" }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nome_incollato() {
        let s = "2026-12-16 10.00.00";
        assert_eq!(
            pasted_name("image.png", "image/png", s),
            "Incollata 2026-12-16 10.00.00.png"
        );
        assert_eq!(
            pasted_name("", "image/jpeg", s),
            "Incollata 2026-12-16 10.00.00.jpg"
        );
        assert_eq!(pasted_name("foto.webp", "image/webp", s), "foto.webp");
    }

    #[test]
    fn chat_file_reads_image_size() {
        // Intestazione PNG minima: firma + chunk IHDR 640x480.
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png.extend_from_slice(&640u32.to_be_bytes());
        png.extend_from_slice(&480u32.to_be_bytes());
        png.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
        let f = ChatFile::new("__chat/a.png".into(), "a.png".into(), None, &png);
        assert_eq!((f.w, f.h), (Some(640), Some(480)));
        let t = ChatFile::new("__chat/a.txt".into(), "a.txt".into(), None, b"ciao");
        assert_eq!((t.w, t.h, t.size), (None, None, 4));
    }

    #[test]
    fn mention_query_detects_last_token() {
        assert_eq!(mention_query("ciao @ma"), Some("ma"));
        assert_eq!(mention_query("@"), Some(""));
        assert_eq!(mention_query("ciao @ma "), None);
        assert_eq!(mention_query("mail@x"), None);
        assert_eq!(apply_mention("ciao @ma", "mario"), "ciao @mario ");
    }

    #[test]
    fn link_per_anteprima() {
        assert_eq!(
            first_link("guarda https://example.org/a."),
            Some("https://example.org/a".into())
        );
        assert_eq!(
            first_link("[x](https://example.org/b)"),
            Some("https://example.org/b".into())
        );
        assert_eq!(first_link("`https://example.org/c` no"), None);
        assert_eq!(
            first_link("```\nhttps://a.it\n``` e https://b.it"),
            Some("https://b.it".into())
        );
        assert_eq!(
            first_link("https://it.wikipedia.org/wiki/A_(b)"),
            Some("https://it.wikipedia.org/wiki/A_(b)".into())
        );
        assert_eq!(first_link("niente"), None);
    }

    #[test]
    fn reazioni_raggruppate() {
        let item = |id: &str, sender: &str, key: &str| TimelineItem {
            room_id: "!r".into(),
            event_id: id.into(),
            sender: sender.into(),
            ts: 0,
            kind: ItemKind::Reaction {
                target: "$m".into(),
                key: key.into(),
            },
            txn: None,
            delivery: matrix::Delivery::Sent,
        };
        let list = vec![
            item("$1", "@a", "👍"),
            item("$2", "@b", "👍"),
            item("$3", "@b", "👍"),
            item("$4", "@a", "❤️"),
        ];
        let g = group_reactions(&list, "@b");
        let gs = &g["$m"];
        assert_eq!(gs.len(), 2);
        assert_eq!(gs[0].users, vec!["@a".to_string(), "@b".to_string()]);
        assert_eq!(gs[0].mine.as_ref().map(|m| m.0.as_str()), Some("$2"));
        assert!(gs[1].mine.is_none());
    }

    #[test]
    fn unique_names() {
        let taken = vec!["a.png".to_string(), "a-2.png".to_string()];
        assert_eq!(unique_name("b.png", &taken), "b.png");
        assert_eq!(unique_name("a.png", &taken), "a-3.png");
        assert_eq!(unique_name(".env", &[".env".into()]), ".env-2");
    }
}

/// Stato di un messaggio proprio non ancora confermato dal server, con le azioni per
/// riprovare o annullare l'invio.
#[component]
fn DeliveryStatus(item: matrix::TimelineItem) -> Element {
    let store = use_context::<Store>();
    let txn = item.txn.clone().unwrap_or_default();
    let rid = item.room_id.clone();
    let act = move |retry: bool| {
        let (rid, txn) = (rid.clone(), txn.clone());
        spawn(async move {
            let Some(room) = store.report(matrix::room(&store.client(), &rid)) else {
                return;
            };
            let res = if retry {
                matrix::retry_local(&room, &txn).await
            } else {
                matrix::cancel_local(&room, &txn).await
            };
            store.report(res);
        });
    };
    let retry = act.clone();
    let cancel = act;
    match &item.delivery {
        matrix::Delivery::Sent => rsx! {},
        matrix::Delivery::Sending => rsx! {
            div { class: "delivery",
                Icon { name: "clock" }
                if *store.online.read() { "Invio…" } else { "In attesa della rete" }
                button { class: "link-btn", onclick: move |_| cancel(false), "Annulla" }
            }
        },
        matrix::Delivery::Failed { error, recoverable } => {
            let text = if *recoverable {
                "Non inviato: rete assente, nuovo tentativo a breve".to_string()
            } else {
                format!("Non inviato: {error}")
            };
            rsx! {
                div { class: "delivery failed", title: "{error}",
                    Icon { name: "alert" }
                    "{text}"
                    button { class: "link-btn", onclick: move |_| retry(true), "Riprova" }
                    button { class: "link-btn", onclick: move |_| cancel(false), "Annulla" }
                }
            }
        }
    }
}
