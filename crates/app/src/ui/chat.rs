//! Chat della stanza: markdown, file condivisi (cartella `__chat`) e menzioni `@utente`.
use dioxus::prelude::*;

use crate::{
    markdown::{self, Highlight},
    matrix::{self, CHAT_FOLDER, ChatFile, ItemKind, MediaKind, MemberInfo},
    store::{History, Store},
    ui::{
        EmptyState, day_of,
        files::{human_size, open_url},
        format_day, format_ts,
        icons::{Avatar, Icon},
        short_name,
    },
};

const MAX_SUGGESTIONS: usize = 6;
/// Messaggi consecutivi dello stesso autore entro questo intervallo si raggruppano.
const GROUP_MS: u64 = 5 * 60 * 1000;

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

#[component]
pub fn Chat(room_id: String) -> Element {
    let store = use_context::<Store>();
    let mut draft = use_signal(String::new);
    let mut sel = use_signal(|| 0usize);
    let mut closed = use_signal(|| false);
    let mut uploading = use_signal(|| 0usize);

    // Cronologia: se è già in cache (precaricata) si vede subito; si scarica solo se manca
    // o se la sync ha saltato eventi. `spawn_forever`: cambiare stanza a metà non deve
    // lasciare il caricamento segnato come in corso.
    let rid = room_id.clone();
    use_hook(move || dioxus::core::spawn_forever(store.ensure_history(rid, History::Chat)));
    let loaded = store.is_loaded(&room_id, History::Chat);

    // Membri della stanza, per l'autocompletamento delle menzioni.
    let rid = room_id.clone();
    let members = use_resource(move || {
        let rid = rid.clone();
        async move {
            let room = matrix::room(&store.client(), &rid).ok()?;
            matrix::members(&room).await.ok()
        }
    });
    let bot = store
        .api
        .read()
        .as_ref()
        .and_then(|a| a.service_user_id())
        .unwrap_or_default();
    let me = store
        .client
        .read()
        .as_ref()
        .and_then(|c| c.user_id().map(|u| u.to_string()))
        .unwrap_or_default();

    let messages: Vec<_> = store
        .timelines
        .read()
        .get(&room_id)
        .map(|l| {
            l.iter()
                .filter(|i| matches!(i.kind, ItemKind::Message { .. }))
                .cloned()
                .collect()
        })
        .unwrap_or_default();

    let suggestions: Vec<MemberInfo> = match mention_query(&draft()) {
        Some(q) if !closed() => {
            let q = q.to_lowercase();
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
                })
                .take(MAX_SUGGESTIONS)
                .collect()
        }
        _ => Vec::new(),
    };
    let sel_idx = sel().min(suggestions.len().saturating_sub(1));

    let send_rid = room_id.clone();
    let send = use_callback(move |_: ()| {
        let text = draft().trim().to_string();
        if text.is_empty() {
            return;
        }
        draft.set(String::new());
        let rid = send_rid.clone();
        let list = members.read().clone().flatten().unwrap_or_default();
        spawn(async move {
            if let Some(room) = store.report(matrix::room(&store.client(), &rid)) {
                let sent = store.report(matrix::send_text(&room, &text, &list).await);
                // Invio fallito (rete assente): il testo torna nel composer, non si perde.
                if sent.is_none() && draft.peek().trim().is_empty() {
                    draft.set(text);
                }
            }
        });
    });

    let up_rid = room_id.clone();
    let on_attach = move |evt: FormEvent| {
        let rid = up_rid.clone();
        let files = evt.files();
        spawn(async move {
            let api = store.api();
            let folder = format!("{CHAT_FOLDER}/");
            let mut taken: Vec<String> = api
                .list_files(&rid, &folder)
                .await
                .map(|l| l.entries.into_iter().map(|e| e.name).collect())
                .unwrap_or_default();
            let Some(room) = store.report(matrix::room(&store.client(), &rid)) else {
                return;
            };
            for file in files {
                uploading += 1;
                let name = unique_name(&file.name(), &taken);
                let ct = file.content_type();
                match file.read_bytes().await {
                    Ok(bytes) => {
                        let path = format!("{folder}{name}");
                        let mut cf = ChatFile::new(path.clone(), name.clone(), ct.clone(), &bytes);
                        if store
                            .report(
                                api.upload_file(&rid, &path, ct.clone(), bytes.to_vec())
                                    .await,
                            )
                            .is_some()
                        {
                            taken.push(name.clone());
                            crate::thumb::attach(&api, &rid, &mut cf, &bytes).await;
                            store.report(matrix::send_file(&room, &cf).await);
                        }
                    }
                    Err(e) => store.set_error(format!("Lettura {name}: {e}")),
                }
                uploading -= 1;
            }
        });
    };

    let key_sugg = suggestions.clone();
    let on_key = move |e: KeyboardEvent| {
        let n = key_sugg.len();
        match e.key() {
            Key::ArrowDown if n > 0 => {
                e.prevent_default();
                sel.set((sel_idx + 1) % n);
            }
            Key::ArrowUp if n > 0 => {
                e.prevent_default();
                sel.set((sel_idx + n - 1) % n);
            }
            Key::Enter | Key::Tab if n > 0 => {
                e.prevent_default();
                let lp = short_name(&key_sugg[sel_idx].user_id);
                draft.set(apply_mention(&draft(), &lp));
                sel.set(0);
            }
            Key::Escape if n > 0 => closed.set(true),
            Key::Enter if !e.modifiers().shift() => {
                e.prevent_default();
                send.call(());
            }
            _ => {}
        }
    };

    // Righe in ordine cronologico: (messaggio, intestazione, separatore del giorno).
    let mut rows = Vec::with_capacity(messages.len());
    let mut prev: Option<&matrix::TimelineItem> = None;
    for m in &messages {
        let new_day = prev.is_none_or(|p| day_of(p.ts) != day_of(m.ts));
        let head = new_day
            || prev.is_none_or(|p| p.sender != m.sender || m.ts.saturating_sub(p.ts) > GROUP_MS);
        rows.push((m.clone(), head, new_day.then(|| format_day(m.ts))));
        prev = Some(m);
    }

    rsx! {
        div { class: "chat",
            div { class: "messages",
                if !loaded {
                    ChatSkeleton {}
                } else if rows.is_empty() {
                    EmptyState {
                        icon: "chat",
                        title: "Ancora nessun messaggio",
                        text: "Rompi il ghiaccio: scrivi il primo messaggio della stanza.",
                    }
                }
                for (m , head , day) in rows.into_iter().rev() {
                    if let ItemKind::Message { body, mentions, file } = &m.kind {
                        div {
                            key: "{m.event_id}",
                            class: if head { "msg-row head" } else { "msg-row" },
                            if let Some(d) = day {
                                div { class: "day-divider",
                                    span { "{d}" }
                                }
                            }
                            div {
                                class: format!(
                                    "msg{}{}",
                                    if m.sender == me { " mine" } else { "" },
                                    if mentions.contains(&me) { " mentioned" } else { "" },
                                ),
                                div { class: "msg-gutter",
                                    if head && m.sender != me {
                                        Avatar {
                                            seed: m.sender.clone(),
                                            label: m.sender.clone(),
                                            size: "sm",
                                        }
                                    }
                                }
                                div { class: "msg-main",
                                    if head {
                                        div { class: "msg-head",
                                            if m.sender != me {
                                                strong { "{short_name(&m.sender)}" }
                                            }
                                            span { "{format_ts(m.ts)}" }
                                        }
                                    }
                                    if let Some(f) = file {
                                        div { class: "bubble attachment-bubble", title: "{format_ts(m.ts)}",
                                            Attachment { room_id: room_id.clone(), file: f.clone() }
                                        }
                                    } else {
                                        div { class: "bubble", title: "{format_ts(m.ts)}",
                                            div {
                                                class: "md",
                                                dangerous_inner_html: markdown::render(
                                                    body,
                                                    &mentions
                                                        .iter()
                                                        .map(|u| Highlight {
                                                            localpart: short_name(u),
                                                            is_me: *u == me,
                                                        })
                                                        .collect::<Vec<_>>(),
                                                ),
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            div { class: "composer-wrap",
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
                                        draft.set(apply_mention(&draft(), &lp));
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
                }
                form {
                    class: "composer",
                    onsubmit: move |evt: FormEvent| {
                        evt.prevent_default();
                        send.call(());
                    },
                    label {
                        class: "icon-btn ghost",
                        title: "Condividi file (finisce in File → __chat)",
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
                        class: "composer-input",
                        rows: 1,
                        value: "{draft}",
                        placeholder: "Scrivi un messaggio…",
                        oninput: move |e| {
                            draft.set(e.value());
                            closed.set(false);
                        },
                        onkeydown: on_key,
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
                    if uploading() > 0 {
                        "Caricamento di {uploading} file… · "
                    }
                    "Invio per inviare · Maiusc+Invio per andare a capo · markdown e `codice` · @ per menzionare"
                }
            }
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
    let download = move |_| {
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
                                        move |_| {
                                            let (rid, path) = (rid.clone(), path.clone());
                                            async move {
                                                if let Some(u) = store.media_url(&rid, &path, false).await {
                                                    open_url(&u);
                                                }
                                            }
                                        }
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
                    onclick: download,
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
    fn unique_names() {
        let taken = vec!["a.png".to_string(), "a-2.png".to_string()];
        assert_eq!(unique_name("b.png", &taken), "b.png");
        assert_eq!(unique_name("a.png", &taken), "a-3.png");
        assert_eq!(unique_name(".env", &[".env".into()]), ".env-2");
    }
}
