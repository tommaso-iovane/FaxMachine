//! Cartella file della stanza (S3 tramite il backend).
use dioxus::prelude::*;

use crate::{
    matrix,
    store::Store,
    ui::{EmptyState, icons::Icon},
};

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
    let mut confirm_delete = use_signal(|| None::<String>);

    let rid = room_id.clone();
    let mut listing = use_resource(move || {
        let (rid, p) = (rid.clone(), prefix());
        async move {
            store
                .api()
                .list_files(&rid, &p)
                .await
                .map(|mut l| {
                    // Le anteprime delle immagini (`.thumbs/`) sono un dettaglio interno.
                    l.entries.retain(|e| !e.name.starts_with('.'));
                    l
                })
                .map_err(|e| e.to_string())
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
                        store.report(
                            store
                                .api()
                                .upload_file(&rid, &path, ct, bytes.to_vec())
                                .await,
                        );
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
                Some(Ok(l)) if l.entries.is_empty() => rsx! {
                    EmptyState { icon: "folder", title: "Cartella vuota",
                        text: "Carica i primi file o crea una cartella per organizzarli." }
                },
                Some(Ok(l)) => rsx! {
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
                                                button { class: "file-name", title: "Scarica",
                                                    onclick: {
                                                        let (rid, p) = (room_id.clone(), f.path.clone());
                                                        move |_| { let (rid, p) = (rid.clone(), p.clone()); async move {
                                                            if let Some(url) = store.report(store.api().download_url(&rid, &p, false).await) {
                                                                open_url(&url);
                                                            }
                                                        }}
                                                    },
                                                    {
                                                        let (k, label) = file_kind(&f.name);
                                                        rsx! { span { class: "file-icon {k}", span { class: "file-ext", "{label}" } } }
                                                    }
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
