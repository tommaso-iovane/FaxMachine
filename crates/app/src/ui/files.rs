//! Cartella file della stanza (S3 tramite il backend).
use dioxus::prelude::*;

use std::collections::HashSet;

use shared::FileEntry;

use crate::{
    matrix,
    store::Store,
    thumb::THUMBS_DIR,
    ui::{EmptyState, icons::Icon},
};

/// Cosa si può mostrare di un file nell'anteprima.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Preview {
    Image,
    Video,
    Audio,
    Pdf,
    Text,
    None,
}

/// File di testo oltre questa dimensione non si scaricano per l'anteprima.
const MAX_TEXT_PREVIEW: u64 = 512 * 1024;
/// Le immagini senza anteprima ridotta si mostrano in miniatura solo sotto questa soglia.
const MAX_INLINE_THUMB: u64 = 2 * 1024 * 1024;

fn ext(name: &str) -> String {
    name.rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default()
}

fn preview_kind(name: &str, size: u64) -> Preview {
    let e = ext(name);
    match e.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "avif" | "bmp" | "svg" => Preview::Image,
        "mp4" | "webm" | "mov" | "m4v" | "ogv" => Preview::Video,
        "mp3" | "ogg" | "oga" | "opus" | "wav" | "m4a" | "aac" | "flac" => Preview::Audio,
        "pdf" => Preview::Pdf,
        _ if size <= MAX_TEXT_PREVIEW
            && (crate::highlight::supported(&e)
                || matches!(
                    e.as_str(),
                    "txt" | "md" | "markdown" | "csv" | "tsv" | "log" | "rst" | "srt" | "vtt"
                )) =>
        {
            Preview::Text
        }
        _ => Preview::None,
    }
}

/// Percorso dell'anteprima ridotta di un'immagine, se esiste (vedi `thumb.rs`).
fn thumb_for(entry: &FileEntry, thumbs: &HashSet<String>) -> Option<String> {
    let (dir, name) = match entry.path.rsplit_once('/') {
        Some((d, n)) => (format!("{d}/"), n),
        None => (String::new(), entry.path.as_str()),
    };
    ["webp", "jpg"]
        .iter()
        .map(|x| format!("{name}.{x}"))
        .find(|t| thumbs.contains(t))
        .map(|t| format!("{dir}{THUMBS_DIR}/{t}"))
}

pub fn open_url(url: &str) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = open::that(url);
    }
    #[cfg(target_arch = "wasm32")]
    {
        let js = format!(
            "window.open({}, '_blank')",
            serde_json::to_string(url).unwrap()
        );
        document::eval(&js);
    }
}

/// Bottone che invita l'account di servizio nella stanza (stanze create altrove).
#[component]
pub fn EnableService(room_id: String, on_done: EventHandler<()>) -> Element {
    let store = use_context::<Store>();
    rsx! {
        div { class: "callout",
            span { class: "callout-icon", Icon { name: "server" } }
            div { class: "callout-body",
                strong { "Servizio non attivo in questa stanza" }
                p { "File e chiamate richiedono che il servizio di backend sia membro della stanza." }
            }
            button { class: "btn primary",
                onclick: move |_| { let rid = room_id.clone(); async move {
                    let Some(bot) = store.api.read().as_ref().and_then(|a| a.service_user_id()) else { return };
                    if let Some(room) = store.report(matrix::room(&store.client(), &rid))
                        && store.report(matrix::invite(&room, &bot).await).is_some() {
                            on_done.call(());
                        }
                }},
                "Abilita servizio"
            }
        }
    }
}

/// Classe colore e etichetta del tipo di file, dall'estensione.
fn file_kind(name: &str) -> (&'static str, String) {
    let ext = name
        .rsplit_once('.')
        .map(|(_, e)| e.to_lowercase())
        .unwrap_or_default();
    let class = match ext.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "heic" => "k-img",
        "pdf" => "k-pdf",
        "doc" | "docx" | "odt" | "txt" | "md" | "rtf" => "k-doc",
        "xls" | "xlsx" | "ods" | "csv" => "k-sheet",
        "zip" | "tar" | "gz" | "7z" | "rar" => "k-zip",
        "mp4" | "mov" | "webm" | "mkv" | "mp3" | "wav" | "ogg" => "k-media",
        _ => "k-other",
    };
    let label = if ext.is_empty() || ext.len() > 4 {
        "FILE".into()
    } else {
        ext.to_uppercase()
    };
    (class, label)
}

#[component]
pub fn Files(room_id: String) -> Element {
    let store = use_context::<Store>();
    let mut prefix = use_signal(String::new);
    let mut new_folder = use_signal(String::new);
    let mut show_new_folder = use_signal(|| false);
    let mut uploading = use_signal(|| 0usize);
    // Avanzamento del file in caricamento (percentuale).
    let mut percent = use_signal(|| None::<u8>);
    let mut confirm_delete = use_signal(|| None::<String>);

    let mut preview = use_signal(|| None::<FileEntry>);

    let rid = room_id.clone();
    let mut listing = use_resource(move || {
        let (rid, p) = (rid.clone(), prefix());
        async move {
            let api = store.api();
            let mut l = api.list_files(&rid, &p).await.map_err(|e| e.to_string())?;
            // Le anteprime delle immagini (`.thumbs/`) sono un dettaglio interno: non si
            // elencano, ma servono per le miniature.
            let has_thumbs = l.entries.iter().any(|e| e.is_dir && e.name == THUMBS_DIR);
            l.entries.retain(|e| !e.name.starts_with('.'));
            let mut thumbs = HashSet::new();
            if has_thumbs && let Ok(t) = api.list_files(&rid, &format!("{p}{THUMBS_DIR}/")).await {
                thumbs.extend(t.entries.into_iter().map(|e| e.name));
            }
            Ok::<_, String>((l, thumbs))
        }
    });

    let crumbs: Vec<(String, String)> = {
        let p = prefix();
        let mut acc = String::new();
        p.split('/')
            .filter(|s| !s.is_empty())
            .map(|seg| {
                acc.push_str(seg);
                acc.push('/');
                (seg.to_string(), acc.clone())
            })
            .collect()
    };

    let up_rid = room_id.clone();
    let on_upload = move |evt: FormEvent| {
        let rid = up_rid.clone();
        let files = evt.files();
        spawn(async move {
            for file in files {
                uploading += 1;
                let name = file.name();
                let ct = file.content_type();
                let path = format!("{}{}", prefix.peek(), name);
                match file.read_bytes().await {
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
                        let res = store
                            .api()
                            .upload_file_progress(&rid, &path, ct, bytes.to_vec(), &on_progress)
                            .await;
                        percent.set(None);
                        if let Err(e) = res {
                            store.set_error(upload_error(&name, big, e));
                        }
                    }
                    Err(e) => store.set_error(format!("Lettura {name}: {e}")),
                }
                uploading -= 1;
            }
            listing.restart();
        });
    };

    let mk_rid = room_id.clone();
    let create_folder = move |evt: FormEvent| {
        evt.prevent_default();
        let name = new_folder().trim().trim_matches('/').to_string();
        if name.is_empty() {
            return;
        }
        let rid = mk_rid.clone();
        spawn(async move {
            let path = format!("{}{}", prefix.peek(), name);
            if store
                .report(store.api().create_folder(&rid, &path).await)
                .is_some()
            {
                new_folder.set(String::new());
                show_new_folder.set(false);
                listing.restart();
            }
        });
    };

    rsx! {
        div { class: "page",
            if let Some(f) = preview() {
                FilePreview { room_id: room_id.clone(), entry: f, on_close: move |_| preview.set(None) }
            }
            div { class: "page-head",
                div {
                    h2 { "File" }
                    nav { class: "breadcrumb", aria_label: "Percorso",
                        button { class: "crumb", onclick: move |_| prefix.set(String::new()),
                            Icon { name: "folder" } "Tutti i file"
                        }
                        for (seg, full) in crumbs {
                            Icon { name: "chevron-right", class: "crumb-sep" }
                            button { class: "crumb", onclick: move |_| prefix.set(full.clone()), "{seg}" }
                        }
                    }
                }
                div { class: "row",
                    button { class: "btn", onclick: move |_| show_new_folder.toggle(),
                        Icon { name: "folder-plus" } span { class: "hide-sm", "Nuova cartella" }
                    }
                    label { class: "btn primary",
                        if uploading() > 0 {
                            Icon { name: "loader", class: "spin" } "Caricamento ({uploading})"
                            if let Some(p) = percent() { " · {p}%" }
                            if let Some(p) = percent() {
                                span { class: "btn-progress", style: "width: {p}%" }
                            }
                        } else {
                            Icon { name: "upload" } "Carica"
                        }
                        input { r#type: "file", multiple: true, class: "sr-only", onchange: on_upload }
                    }
                }
            }
            if show_new_folder() {
                form { class: "inline-form reveal", onsubmit: create_folder,
                    div { class: "input-icon grow",
                        Icon { name: "folder" }
                        input { class: "input", value: "{new_folder}", placeholder: "Nome della cartella", autofocus: true,
                            oninput: move |e| new_folder.set(e.value()) }
                    }
                    button { r#type: "button", class: "btn ghost", onclick: move |_| show_new_folder.set(false), "Annulla" }
                    button { r#type: "submit", class: "btn primary", disabled: new_folder().trim().is_empty(), "Crea" }
                }
            }
            match &*listing.read() {
                None => rsx! {
                    div { class: "table-card",
                        for i in 0..4 { div { key: "{i}", class: "skeleton-row", span { class: "skeleton sq" } span { class: "skeleton line" } } }
                    }
                },
                Some(Err(e)) if e.contains("non è membro") => rsx! {
                    EnableService { room_id: room_id.clone(), on_done: move |_| listing.restart() }
                },
                Some(Err(e)) => rsx! { div { class: "callout danger", span { class: "callout-icon", Icon { name: "alert" } } p { "{e}" } } },
                Some(Ok((l, _))) if l.entries.is_empty() => rsx! {
                    EmptyState { icon: "folder", title: "Cartella vuota",
                        text: "Carica i primi file o crea una cartella per organizzarli." }
                },
                Some(Ok((l, thumbs))) => rsx! {
                    div { class: "table-card",
                        table { class: "table",
                            thead { tr { th { "Nome" } th { class: "hide-sm", "Dimensione" } th {} } }
                            tbody {
                                for f in l.entries.clone() {
                                    tr { key: "{f.path}",
                                        td {
                                            if f.is_dir {
                                                button { class: "file-name", onclick: { let p = f.path.clone(); move |_| prefix.set(p.clone()) },
                                                    span { class: "file-icon k-folder", Icon { name: "folder" } }
                                                    span { class: "truncate", "{f.name}" }
                                                }
                                            } else {
                                                button { class: "file-name", title: "Apri anteprima",
                                                    onclick: { let f = f.clone(); move |_| preview.set(Some(f.clone())) },
                                                    FileThumb { room_id: room_id.clone(), entry: f.clone(), thumb: thumb_for(&f, thumbs) }
                                                    span { class: "truncate", "{f.name}" }
                                                }
                                            }
                                        }
                                        td { class: "muted hide-sm", if f.is_dir { "—" } else { "{human_size(f.size)}" } }
                                        td { class: "actions",
                                            if confirm_delete().as_deref() == Some(f.path.as_str()) {
                                                div { class: "confirm reveal",
                                                    button { class: "btn ghost sm", onclick: move |_| confirm_delete.set(None), "Annulla" }
                                                    button { class: "btn danger sm",
                                                        onclick: {
                                                            let (rid, p) = (room_id.clone(), f.path.clone());
                                                            move |_| { let (rid, p) = (rid.clone(), p.clone()); async move {
                                                                confirm_delete.set(None);
                                                                if store.report(store.api().delete_path(&rid, &p).await).is_some() {
                                                                    listing.restart();
                                                                }
                                                            }}
                                                        },
                                                        "Elimina"
                                                    }
                                                }
                                            } else {
                                                button { class: "icon-btn ghost sm danger-hover", title: "Elimina",
                                                    onclick: { let p = f.path.clone(); move |_| confirm_delete.set(Some(p.clone())) },
                                                    Icon { name: "trash" }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                },
            }
        }
    }
}

pub fn human_size(b: u64) -> String {
    const U: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = b as f64;
    let mut i = 0;
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{b} B")
    } else {
        format!("{v:.1} {}", U[i])
    }
}

/// Icona del file, o una miniatura per le immagini (l'anteprima ridotta se c'è, altrimenti
/// l'originale se è piccolo). Dimensione fissa: il caricamento non sposta la tabella.
#[component]
fn FileThumb(room_id: String, entry: FileEntry, thumb: Option<String>) -> Element {
    let store = use_context::<Store>();
    let mut failed = use_signal(|| false);
    let src_path = match preview_kind(&entry.name, entry.size) {
        Preview::Image => {
            thumb.or_else(|| (entry.size <= MAX_INLINE_THUMB).then(|| entry.path.clone()))
        }
        _ => None,
    };
    let url = use_resource(move || {
        let (rid, p) = (room_id.clone(), src_path.clone());
        async move {
            match p {
                Some(p) => store.media_url(&rid, &p, false).await,
                None => None,
            }
        }
    });
    let (k, label) = file_kind(&entry.name);
    match url.read().clone().flatten() {
        Some(u) if !failed() => rsx! {
            span { class: "file-icon file-thumb",
                img { src: "{u}", alt: "", loading: "lazy", decoding: "async",
                    onerror: move |_| failed.set(true) }
            }
        },
        _ => rsx! { span { class: "file-icon {k}", span { class: "file-ext", "{label}" } } },
    }
}

/// Anteprima di un file in un riquadro: immagini, video, audio, PDF e testo (con la
/// sintassi evidenziata). Gli altri file si scaricano.
#[component]
fn FilePreview(room_id: String, entry: FileEntry, on_close: EventHandler<()>) -> Element {
    let store = use_context::<Store>();
    let kind = preview_kind(&entry.name, entry.size);
    let (rid, path) = (room_id.clone(), entry.path.clone());
    let url = use_resource(move || {
        let (rid, path) = (rid.clone(), path.clone());
        async move { store.media_url(&rid, &path, false).await }
    });
    // Testo: si scarica e si mostra (solo file piccoli, vedi MAX_TEXT_PREVIEW).
    let text = use_resource(move || async move {
        if kind != Preview::Text {
            return None;
        }
        let u = url.read().clone().flatten()?;
        let res = crate::api::http_client().get(&u).send().await.ok()?;
        res.error_for_status().ok()?.text().await.ok()
    });
    let lang = ext(&entry.name);
    let (rid, path) = (room_id.clone(), entry.path.clone());
    let download = move |_| {
        let (rid, path) = (rid.clone(), path.clone());
        async move {
            if let Some(u) = store.report(store.api().download_url(&rid, &path, false).await) {
                open_url(&u);
            }
        }
    };
    let src = url.read().clone().flatten();

    rsx! {
        div { class: "modal-backdrop", onclick: move |_| on_close.call(()),
            onkeydown: move |e: KeyboardEvent| if e.key() == Key::Escape { on_close.call(()) },
            div { class: "modal preview-modal", role: "dialog", aria_label: "Anteprima di {entry.name}",
                onclick: move |e| e.stop_propagation(),
                div { class: "modal-head",
                    div { class: "preview-title",
                        h2 { class: "truncate", "{entry.name}" }
                        p { class: "muted", "{human_size(entry.size)}" }
                    }
                    div { class: "row",
                        button { class: "btn sm", onclick: download, Icon { name: "download" } "Scarica" }
                        button { r#type: "button", class: "icon-btn ghost sm", title: "Chiudi",
                            onmounted: move |e| async move { let _ = e.set_focus(true).await; },
                            onclick: move |_| on_close.call(()), Icon { name: "x" } }
                    }
                }
                div { class: "preview-body",
                    match (kind, src) {
                        (_, None) if kind != Preview::None => rsx! {
                            div { class: "preview-loading", Icon { name: "loader", class: "spin" } }
                        },
                        (Preview::Image, Some(u)) => rsx! { img { class: "preview-media", src: "{u}", alt: "{entry.name}" } },
                        (Preview::Video, Some(u)) => rsx! { video { class: "preview-media", src: "{u}", controls: true, autoplay: true } },
                        (Preview::Audio, Some(u)) => rsx! { audio { src: "{u}", controls: true, autoplay: true } },
                        (Preview::Pdf, Some(u)) => rsx! { iframe { class: "preview-pdf", src: "{u}", title: "{entry.name}" } },
                        (Preview::Text, Some(_)) => match text.read().clone() {
                            None => rsx! { div { class: "preview-loading", Icon { name: "loader", class: "spin" } } },
                            Some(None) => rsx! { p { class: "muted", "Impossibile leggere il file." } },
                            Some(Some(t)) => rsx! {
                                div { class: "md preview-text",
                                    div { class: "code-block",
                                        pre { code { dangerous_inner_html: crate::highlight::highlight(&t, &lang) } }
                                    }
                                }
                            },
                        },
                        _ => rsx! {
                            EmptyState { icon: "file", title: "Anteprima non disponibile",
                                text: "Questo tipo di file si apre dopo averlo scaricato." }
                        },
                    }
                }
            }
        }
    }
}

/// Messaggio per un upload fallito: per i file grandi ricorda che riprovando si riparte
/// dalle parti già caricate.
pub(crate) fn upload_error(name: &str, resumable: bool, e: anyhow::Error) -> String {
    if resumable {
        format!(
            "Caricamento di {name} interrotto: {e}. Caricalo di nuovo nella stessa cartella per riprendere da dove si è fermato."
        )
    } else {
        format!("Caricamento di {name} non riuscito: {e}")
    }
}
