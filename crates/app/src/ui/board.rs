//! Bacheca: post (evento custom `it.faxmachine.board.post`) in markdown, con allegati
//! nella cartella `__posts/` della stanza e commenti.
//!
//! Rispetto a Teams: anteprima del markdown prima di pubblicare, barra di formattazione
//! con scorciatoie, trascinamento dei file, ricerca nei post e commenti compressi.
use dioxus::{html::HasFileData, prelude::*};

use crate::{
    markdown,
    matrix::{self, ChatFile, ItemKind, POSTS_FOLDER, TimelineItem},
    store::Store,
    ui::{
        EmptyState,
        chat::{Attachment, unique_name},
        files::human_size,
        format_day, format_ts,
        icons::{Avatar, Icon},
        short_name,
    },
};

/// Commenti visibili prima di «Mostra altri».
const VISIBLE_COMMENTS: usize = 3;
const EDITOR_ID: &str = "post-editor";

/// File scelto nel composer, non ancora caricato.
#[derive(Clone, PartialEq)]
struct Pending {
    name: String,
    content_type: Option<String>,
    bytes: Vec<u8>,
}

/// Azione della barra di formattazione.
#[derive(Clone, Copy, PartialEq)]
enum Fmt {
    Bold,
    Italic,
    Strike,
    Code,
    Link,
    Heading,
    List,
    Ordered,
    Quote,
}

impl Fmt {
    const ALL: [Fmt; 9] = [
        Fmt::Bold,
        Fmt::Italic,
        Fmt::Strike,
        Fmt::Heading,
        Fmt::Quote,
        Fmt::Code,
        Fmt::Link,
        Fmt::List,
        Fmt::Ordered,
    ];

    fn icon(self) -> &'static str {
        match self {
            Fmt::Bold => "bold",
            Fmt::Italic => "italic",
            Fmt::Strike => "strike",
            Fmt::Code => "code",
            Fmt::Link => "link",
            Fmt::Heading => "heading",
            Fmt::List => "list",
            Fmt::Ordered => "list-ordered",
            Fmt::Quote => "quote",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Fmt::Bold => "Grassetto (Ctrl+B)",
            Fmt::Italic => "Corsivo (Ctrl+I)",
            Fmt::Strike => "Barrato",
            Fmt::Code => "Codice",
            Fmt::Link => "Link (Ctrl+K)",
            Fmt::Heading => "Titolo",
            Fmt::List => "Elenco puntato",
            Fmt::Ordered => "Elenco numerato",
            Fmt::Quote => "Citazione",
        }
    }

    /// `(prima, dopo, segnaposto, a inizio riga)`.
    fn spec(self) -> (&'static str, &'static str, &'static str, bool) {
        match self {
            Fmt::Bold => ("**", "**", "testo in grassetto", false),
            Fmt::Italic => ("_", "_", "testo in corsivo", false),
            Fmt::Strike => ("~~", "~~", "testo barrato", false),
            Fmt::Code => ("`", "`", "codice", false),
            Fmt::Link => ("[", "](https://)", "testo del link", false),
            Fmt::Heading => ("## ", "", "Titolo", true),
            Fmt::List => ("- ", "", "elemento", true),
            Fmt::Ordered => ("1. ", "", "elemento", true),
            Fmt::Quote => ("> ", "", "citazione", true),
        }
    }

    /// Applica la formattazione alla selezione della textarea e notifica `input`.
    fn apply(self, editor: &str) {
        let (before, after, placeholder, line) = self.spec();
        let js = format!(
            r#"(function(){{
  const t = document.getElementById({id}); if (!t) return;
  const before = {before}, after = {after}, ph = {ph}, line = {line}, ordered = {ordered};
  const v = t.value; let s = t.selectionStart, e = t.selectionEnd;
  let text, a, b;
  if (line) {{
    s = v.lastIndexOf("\n", s - 1) + 1;
    const empty = !v.slice(s, e);
    const lines = (v.slice(s, e) || ph).split("\n");
    text = lines.map((l, i) => (ordered ? (i + 1) + ". " : before) + l).join("\n");
    b = s + text.length;
    // riga vuota: si seleziona il segnaposto, così si scrive subito al suo posto
    a = empty ? b - ph.length : b;
  }} else {{
    const sel = v.slice(s, e) || ph;
    text = before + sel + after;
    a = s + before.length; b = a + sel.length;
  }}
  t.focus();
  t.setRangeText(text, s, e, "end");
  t.setSelectionRange(a, b);
  t.dispatchEvent(new Event("input", {{ bubbles: true }}));
}})();"#,
            id = serde_json::to_string(editor).unwrap(),
            before = serde_json::to_string(before).unwrap(),
            after = serde_json::to_string(after).unwrap(),
            ph = serde_json::to_string(placeholder).unwrap(),
            ordered = self == Fmt::Ordered,
        );
        document::eval(&js);
    }
}

/// Testo del post in minuscolo, per la ricerca.
fn haystack(item: &TimelineItem, comments: &[TimelineItem]) -> String {
    let mut s = String::new();
    if let ItemKind::Post { title, body, files } = &item.kind {
        s.push_str(title);
        s.push('\n');
        s.push_str(body);
        for f in files {
            s.push('\n');
            s.push_str(&f.name);
        }
    }
    s.push('\n');
    s.push_str(&short_name(&item.sender));
    for c in comments {
        if let ItemKind::Comment { body, .. } = &c.kind {
            s.push('\n');
            s.push_str(body);
        }
    }
    s.to_lowercase()
}

async fn read_files(files: Vec<dioxus::html::FileData>, store: Store) -> Vec<Pending> {
    let mut out = Vec::new();
    for f in files {
        match f.read_bytes().await {
            Ok(bytes) => out.push(Pending {
                name: f.name(),
                content_type: f.content_type(),
                bytes: bytes.to_vec(),
            }),
            Err(e) => store.set_error(format!("Lettura {}: {e}", f.name())),
        }
    }
    out
}

#[component]
pub fn Board(room_id: String) -> Element {
    let store = use_context::<Store>();
    let mut composing = use_signal(|| false);
    let mut query = use_signal(String::new);

    // Come in chat: dalla cache se c'è, aggiornata in silenzio.
    let rid = room_id.clone();
    use_hook(move || {
        dioxus::core::spawn_forever(store.ensure_history(rid, crate::store::History::Board))
    });
    let jump_rid = room_id.clone();
    use_effect(move || {
        use crate::store::History;
        if store
            .jump
            .read()
            .as_ref()
            .is_some_and(|j| j.room_id == jump_rid && j.kind == History::Board)
        {
            dioxus::core::spawn_forever(crate::ui::search::perform_jump(
                store,
                jump_rid.clone(),
                History::Board,
            ));
        }
    });
    let loaded = store.is_loaded(&room_id, crate::store::History::Board);
    // Gli ospiti leggono e commentano, ma non pubblicano.
    let can_post = store
        .rooms
        .read()
        .iter()
        .find(|r| r.room_id == room_id)
        .is_none_or(|r| r.can_post);
    // Aprendo la bacheca i post nuovi risultano letti (badge nella barra laterale).
    let read_rid = room_id.clone();
    use_effect(move || {
        if store.board_unread(&read_rid) > 0 {
            store.mark_board_read(&read_rid, None);
        }
    });

    let items: Vec<TimelineItem> = store
        .timelines
        .read()
        .get(&room_id)
        .cloned()
        .unwrap_or_default();
    let q = query().trim().to_lowercase();
    let total = items
        .iter()
        .filter(|i| matches!(i.kind, ItemKind::Post { .. }))
        .count();
    let posts: Vec<(TimelineItem, Vec<TimelineItem>)> = items
        .iter()
        .filter(|i| matches!(i.kind, ItemKind::Post { .. }))
        .rev()
        .map(|p| {
            let comments = items
                .iter()
                .filter(|c| matches!(&c.kind, ItemKind::Comment { post_id, .. } if *post_id == p.event_id))
                .cloned()
                .collect::<Vec<_>>();
            (p.clone(), comments)
        })
        .filter(|(p, c)| q.is_empty() || haystack(p, c).contains(&q))
        .collect();

    rsx! {
        div { class: "page narrow board",
            div { class: "page-head",
                div {
                    h2 { "Bacheca" }
                    p { class: "muted",
                        if can_post { "Annunci e discussioni del canale." }
                        else { "Annunci e discussioni del canale. Come ospite puoi leggere e commentare." }
                    }
                }
                if !composing() && can_post {
                    button { class: "btn primary", onclick: move |_| composing.set(true),
                        Icon { name: "plus" }
                        "Nuovo post"
                    }
                }
            }
            if composing() {
                PostComposer { room_id: room_id.clone(), on_close: move |_| composing.set(false) }
            }
            if total > 2 {
                label { class: "board-search",
                    Icon { name: "search" }
                    input {
                        class: "input",
                        r#type: "search",
                        value: "{query}",
                        placeholder: "Cerca nei post, negli allegati e nei commenti…",
                        oninput: move |e| query.set(e.value()),
                    }
                }
            }
            if !loaded && total == 0 {
                div { class: "board-skeleton", aria_busy: "true",
                    for i in 0..2 {
                        div { key: "{i}", class: "card sk-post",
                            div { class: "row", span { class: "skeleton circle sm" } span { class: "skeleton line", style: "width: 30%" } }
                            span { class: "skeleton line", style: "width: 55%; height: 1rem" }
                            span { class: "skeleton line", style: "width: 92%" }
                            span { class: "skeleton line", style: "width: 78%" }
                        }
                    }
                }
            } else if total == 0 && !composing() {
                EmptyState {
                    icon: "board",
                    title: "La bacheca è vuota",
                    text: "Pubblica un post per condividere novità, decisioni o domande con tutta la stanza.",
                }
            } else if posts.is_empty() && total > 0 {
                EmptyState {
                    icon: "search",
                    title: "Nessun risultato",
                    text: "Nessun post corrisponde alla ricerca.",
                }
            }
            for (p , comments) in posts {
                Post {
                    key: "{p.event_id}",
                    room_id: room_id.clone(),
                    comments,
                    post: p,
                }
            }
        }
    }
}

#[component]
fn PostComposer(room_id: String, on_close: EventHandler<()>) -> Element {
    let store = use_context::<Store>();
    let mut title = use_signal(String::new);
    let mut body = use_signal(String::new);
    let mut files = use_signal(Vec::<Pending>::new);
    let mut preview = use_signal(|| false);
    let mut dragging = use_signal(|| false);
    // `Some((fatti, totali))` mentre si pubblica.
    let mut busy = use_signal(|| None::<(usize, usize)>);

    let rid = room_id.clone();
    let publish = use_callback(move |_: ()| {
        let (t, b) = (title().trim().to_string(), body().trim().to_string());
        if t.is_empty() || busy().is_some() {
            return;
        }
        let pending = files();
        let rid = rid.clone();
        busy.set(Some((0, pending.len())));
        // `spawn_forever`: la pubblicazione non deve interrompersi se il composer si smonta.
        dioxus::core::spawn_forever(async move {
            let api = store.api();
            let folder = format!("{POSTS_FOLDER}/");
            let mut taken: Vec<String> = if pending.is_empty() {
                Vec::new()
            } else {
                api.list_files(&rid, &folder)
                    .await
                    .map(|l| l.entries.into_iter().map(|e| e.name).collect())
                    .unwrap_or_default()
            };
            let mut uploaded = Vec::new();
            for (i, f) in pending.into_iter().enumerate() {
                let name = unique_name(&f.name, &taken);
                let path = format!("{folder}{name}");
                let mut cf =
                    ChatFile::new(path.clone(), name.clone(), f.content_type.clone(), &f.bytes);
                if store
                    .report(
                        api.upload_file(&rid, &path, f.content_type.clone(), f.bytes.clone())
                            .await,
                    )
                    .is_none()
                {
                    busy.set(None);
                    return;
                }
                crate::thumb::attach(&api, &rid, &mut cf, &f.bytes).await;
                taken.push(name.clone());
                uploaded.push(cf);
                busy.set(Some((i + 1, busy().map_or(0, |b| b.1))));
            }
            let sent = match store.report(matrix::room(&store.client(), &rid)) {
                Some(room) => store
                    .report(matrix::send_post(&room, &t, &b, &uploaded).await)
                    .is_some(),
                None => false,
            };
            busy.set(None);
            if sent {
                title.set(String::new());
                body.set(String::new());
                files.set(Vec::new());
                on_close.call(());
            }
        });
    });

    let on_pick = move |evt: FormEvent| {
        let picked = evt.files();
        spawn(async move {
            let new = read_files(picked, store).await;
            files.write().extend(new);
        });
    };
    let on_drop = move |evt: DragEvent| {
        evt.prevent_default();
        dragging.set(false);
        let dropped = evt.files();
        spawn(async move {
            let new = read_files(dropped, store).await;
            files.write().extend(new);
        });
    };

    let on_key = move |e: KeyboardEvent| {
        let m = e.modifiers();
        if !(m.ctrl() || m.meta()) {
            return;
        }
        let fmt = match e.key() {
            Key::Enter => {
                e.prevent_default();
                publish.call(());
                return;
            }
            Key::Character(c) if c.eq_ignore_ascii_case("b") => Fmt::Bold,
            Key::Character(c) if c.eq_ignore_ascii_case("i") => Fmt::Italic,
            Key::Character(c) if c.eq_ignore_ascii_case("k") => Fmt::Link,
            _ => return,
        };
        e.prevent_default();
        fmt.apply(EDITOR_ID);
    };

    let working = busy();
    let can_publish = !title().trim().is_empty() && working.is_none();
    let rendered = markdown::render(&body(), &[]);

    rsx! {
        form {
            class: if dragging() { "card post-composer reveal dragging" } else { "card post-composer reveal" },
            onsubmit: move |evt: FormEvent| {
                evt.prevent_default();
                publish.call(());
            },
            ondragover: move |evt: DragEvent| {
                evt.prevent_default();
                dragging.set(true);
            },
            ondragleave: move |_| dragging.set(false),
            ondrop: on_drop,
            input {
                class: "post-title-input",
                value: "{title}",
                placeholder: "Oggetto",
                onmounted: move |e: MountedEvent| async move {
                    let _ = e.data().set_focus(true).await;
                },
                maxlength: 200,
                oninput: move |e| title.set(e.value()),
                onkeydown: move |e: KeyboardEvent| {
                    if e.key() == Key::Enter {
                        e.prevent_default();
                        if e.modifiers().ctrl() || e.modifiers().meta() {
                            publish.call(());
                        }
                    }
                },
            }
            div { class: "editor-bar",
                div { class: "segmented sm",
                    button {
                        r#type: "button",
                        class: if !preview() { "seg active" } else { "seg" },
                        onclick: move |_| preview.set(false),
                        Icon { name: "pencil" }
                        "Scrivi"
                    }
                    button {
                        r#type: "button",
                        class: if preview() { "seg active" } else { "seg" },
                        onclick: move |_| preview.set(true),
                        Icon { name: "eye" }
                        "Anteprima"
                    }
                }
                if !preview() {
                    div { class: "fmt-tools", role: "toolbar",
                        for f in Fmt::ALL {
                            button {
                                r#type: "button",
                                class: "icon-btn ghost sm",
                                title: f.label(),
                                "aria-label": f.label(),
                                // mousedown evita che la textarea perda la selezione
                                onmousedown: move |e: MouseEvent| e.prevent_default(),
                                onclick: move |_| f.apply(EDITOR_ID),
                                Icon { name: f.icon() }
                            }
                        }
                    }
                }
            }
            if preview() {
                div { class: "post-preview",
                    if body().trim().is_empty() {
                        p { class: "muted", "Niente da mostrare." }
                    } else {
                        div { class: "md post-body", dangerous_inner_html: rendered }
                    }
                }
            } else {
                textarea {
                    id: EDITOR_ID,
                    class: "post-editor",
                    rows: 8,
                    value: "{body}",
                    placeholder: "Scrivi il post… Supporta **grassetto**, _corsivo_, elenchi, `codice`, link e tabelle. Trascina qui i file da allegare.",
                    oninput: move |e| body.set(e.value()),
                    onkeydown: on_key,
                }
            }
            if !files().is_empty() {
                ul { class: "pending-files",
                    for (i , f) in files().into_iter().enumerate() {
                        li { key: "{i}-{f.name}", class: "file-chip",
                            Icon { name: "paperclip" }
                            span { class: "file-chip-name", "{f.name}" }
                            span { class: "file-chip-size", "{human_size(f.bytes.len() as u64)}" }
                            button {
                                r#type: "button",
                                class: "icon-btn ghost xs",
                                title: "Rimuovi",
                                disabled: working.is_some(),
                                onclick: move |_| {
                                    files.write().remove(i);
                                },
                                Icon { name: "x" }
                            }
                        }
                    }
                }
            }
            div { class: "composer-actions",
                label {
                    class: "btn ghost",
                    title: "Allega file (finiscono in File → {POSTS_FOLDER})",
                    Icon { name: "paperclip" }
                    "Allega"
                    input {
                        r#type: "file",
                        multiple: true,
                        class: "sr-only",
                        onchange: on_pick,
                    }
                }
                span { class: "composer-tip",
                    match working {
                        Some((done, n)) if n > 0 => rsx! { "Caricamento file {done}/{n}…" },
                        Some(_) => rsx! { "Pubblicazione…" },
                        None => rsx! { "Ctrl+Invio per pubblicare" },
                    }
                }
                button {
                    r#type: "button",
                    class: "btn ghost",
                    disabled: working.is_some(),
                    onclick: move |_| on_close.call(()),
                    "Annulla"
                }
                button {
                    r#type: "submit",
                    class: "btn primary",
                    disabled: !can_publish,
                    if working.is_some() {
                        Icon { name: "loader", class: "spin" }
                    } else {
                        Icon { name: "send" }
                    }
                    "Pubblica"
                }
            }
        }
    }
}

#[component]
fn Post(room_id: String, post: TimelineItem, comments: Vec<TimelineItem>) -> Element {
    let store = use_context::<Store>();
    let mut reply = use_signal(String::new);
    let mut expanded = use_signal(|| false);
    let mut replying = use_signal(|| false);
    // Casella di risposta montata, per darle il focus da «Commenta».
    let mut reply_box = use_signal(|| None::<std::rc::Rc<MountedData>>);
    let focus_reply = move |_| {
        replying.set(true);
        if let Some(el) = reply_box() {
            spawn(async move {
                let _ = el.set_focus(true).await;
            });
        }
    };
    let ItemKind::Post { title, body, files } = &post.kind else {
        return rsx! {};
    };
    let post_id = post.event_id.clone();
    let n = comments.len();
    let hidden = if expanded() {
        0
    } else {
        n.saturating_sub(VISIBLE_COMMENTS)
    };
    let (media, docs): (Vec<ChatFile>, Vec<ChatFile>) =
        files.iter().cloned().partition(|f| f.media().is_some());

    let send = use_callback(move |_: ()| {
        let text = reply().trim().to_string();
        if text.is_empty() {
            return;
        }
        reply.set(String::new());
        let (rid, pid) = (room_id.clone(), post_id.clone());
        spawn(async move {
            if let Some(room) = store.report(matrix::room(&store.client(), &rid)) {
                store.report(matrix::send_comment(&room, &pid, &text).await);
            }
        });
    });

    rsx! {
        article { class: "card post reveal", "data-event": "{post.event_id}",
            header { class: "post-head",
                crate::ui::user::UserAvatar { user_id: post.sender.clone() }
                div { class: "post-meta",
                    crate::ui::user::UserName { user_id: post.sender.clone() }
                    span { "{format_day(post.ts)} · {format_ts(post.ts)}" }
                }
            }
            h3 { class: "post-title", "{title}" }
            if !body.is_empty() {
                div { class: "md post-body", dangerous_inner_html: markdown::render(body, &[]) }
            }
            if !media.is_empty() {
                div { class: "post-media",
                    for f in media {
                        Attachment { key: "{f.path}", room_id: post.room_id.clone(), file: f }
                    }
                }
            }
            if !docs.is_empty() {
                div { class: "post-docs",
                    for f in docs {
                        div { key: "{f.path}", class: "post-doc",
                            Attachment { room_id: post.room_id.clone(), file: f }
                        }
                    }
                }
            }
            div { class: "post-stats",
                button {
                    class: "link-btn",
                    onclick: focus_reply,
                    Icon { name: "comment" }
                    if n == 0 {
                        "Commenta"
                    } else if n == 1 {
                        "1 commento"
                    } else {
                        "{n} commenti"
                    }
                }
            }
            if n > 0 || replying() {
                div { class: "comments",
                    if hidden > 0 {
                        button { class: "link-btn more", onclick: move |_| expanded.set(true),
                            Icon { name: "chevron-down" }
                            if hidden == 1 {
                                "Mostra un altro commento"
                            } else {
                                "Mostra altri {hidden} commenti"
                            }
                        }
                    }
                    for c in comments.into_iter().skip(hidden) {
                        if let ItemKind::Comment { body, .. } = &c.kind {
                            div { key: "{c.event_id}", class: "comment",
                                Avatar {
                                    seed: c.sender.clone(),
                                    label: c.sender.clone(),
                                    size: "xs",
                                }
                                div { class: "comment-bubble",
                                    div { class: "comment-head",
                                        strong { "{short_name(&c.sender)}" }
                                        span { "{format_day(c.ts)} · {format_ts(c.ts)}" }
                                    }
                                    div { class: "md", dangerous_inner_html: markdown::render(body, &[]) }
                                }
                            }
                        }
                    }
                    form {
                        class: "comment-form",
                        onsubmit: move |evt: FormEvent| {
                            evt.prevent_default();
                            send.call(());
                        },
                        textarea {
                            class: "input sm comment-input",
                            rows: 1,
                            value: "{reply}",
                            placeholder: "Rispondi… (markdown, Maiusc+Invio per andare a capo)",
                            onmounted: move |e: MountedEvent| {
                                let el = e.data();
                                reply_box.set(Some(el.clone()));
                                // aperta ora da «Commenta» (post senza commenti)
                                if replying() {
                                    spawn(async move {
                                        let _ = el.set_focus(true).await;
                                    });
                                }
                            },
                            oninput: move |e| reply.set(e.value()),
                            onkeydown: move |e: KeyboardEvent| {
                                if e.key() == Key::Enter && !e.modifiers().shift() {
                                    e.prevent_default();
                                    send.call(());
                                }
                            },
                        }
                        button {
                            r#type: "submit",
                            class: "icon-btn ghost sm",
                            title: "Commenta",
                            disabled: reply().trim().is_empty(),
                            Icon { name: "send" }
                        }
                    }
                }
            }
        }
    }
}
