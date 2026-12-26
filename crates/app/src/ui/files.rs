//! Cartella file della stanza (S3 tramite il backend).
use dioxus::{html::HasFileData, prelude::*};

use std::collections::HashSet;

use shared::{FileEntry, MEMBER_POWER, MODERATOR_POWER, SOUNDBOARD_FOLDER, can_edit_sound};

use crate::{
    matrix::{self, CHAT_FOLDER, POSTS_FOLDER},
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

/// Android: `open` non c'è (cerca xdg-open), si apre il link con un Intent `ACTION_VIEW`.
#[cfg(target_os = "android")]
fn android_view(url: &str) -> anyhow::Result<()> {
    use jni::objects::{JObject, JValue};
    let ctx = ndk_context::android_context();
    // SAFETY: puntatori della JavaVM e dell'Activity forniti da tao all'avvio.
    let vm = unsafe { jni::JavaVM::from_raw(ctx.vm().cast()) }?;
    let activity = unsafe { JObject::from_raw(ctx.context().cast()) };
    let mut env = vm.attach_current_thread()?;
    let jurl = env.new_string(url)?;
    let uri = env
        .call_static_method(
            "android/net/Uri",
            "parse",
            "(Ljava/lang/String;)Landroid/net/Uri;",
            &[JValue::Object(&jurl)],
        )?
        .l()?;
    let action = env.new_string("android.intent.action.VIEW")?;
    let intent = env.new_object(
        "android/content/Intent",
        "(Ljava/lang/String;Landroid/net/Uri;)V",
        &[JValue::Object(&action), JValue::Object(&uri)],
    )?;
    // FLAG_ACTIVITY_NEW_TASK
    env.call_method(
        &intent,
        "addFlags",
        "(I)Landroid/content/Intent;",
        &[JValue::Int(0x1000_0000)],
    )?;
    env.call_method(
        &activity,
        "startActivity",
        "(Landroid/content/Intent;)V",
        &[JValue::Object(&intent)],
    )?;
    Ok(())
}

pub fn open_url(url: &str) {
    #[cfg(target_os = "android")]
    if let Err(e) = android_view(url) {
        tracing::warn!("apertura di {url}: {e}");
    }
    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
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

/// `path` è la cartella `folder` o sta al suo interno.
fn inside(path: &str, folder: &str) -> bool {
    path.trim_end_matches('/') == folder || path.starts_with(&format!("{folder}/"))
}

/// Gli allegati di chat e bacheca non si rinominano: i messaggi e i post puntano ai percorsi
/// (il server lo rifiuta comunque). Gli ospiti non rinominano niente. I suoni della
/// soundboard li rinominano solo chi li ha caricati e i proprietari; la cartella nessuno.
fn renamable(f: &FileEntry, power: i64, me: &str) -> bool {
    if inside(&f.path, SOUNDBOARD_FOLDER) {
        return !f.is_dir && can_edit_sound(f.owner.as_deref(), me, power);
    }
    power >= MEMBER_POWER && !inside(&f.path, CHAT_FOLDER) && !inside(&f.path, POSTS_FOLDER)
}

/// Eliminano i membri; gli allegati di chat e bacheca solo i moderatori, i suoni della
/// soundboard solo chi li ha caricati e i proprietari.
fn deletable(f: &FileEntry, power: i64, me: &str) -> bool {
    if inside(&f.path, SOUNDBOARD_FOLDER) {
        return can_edit_sound(f.owner.as_deref().filter(|_| !f.is_dir), me, power);
    }
    let attachments = inside(&f.path, CHAT_FOLDER) || inside(&f.path, POSTS_FOLDER);
    power
        >= if attachments {
            MODERATOR_POWER
        } else {
            MEMBER_POWER
        }
}

/// Gli ospiti caricano file solo nella chat.
fn can_upload(prefix: &str, power: i64) -> bool {
    power >= MEMBER_POWER || inside(prefix, CHAT_FOLDER)
}

/// Percorso nuovo di `entry` col nome `name` (nella stessa cartella).
fn renamed_path(entry: &FileEntry, name: &str) -> String {
    let path = entry.path.trim_end_matches('/');
    let dir = path
        .rsplit_once('/')
        .map(|(d, _)| format!("{d}/"))
        .unwrap_or_default();
    format!("{dir}{name}{}", if entry.is_dir { "/" } else { "" })
}

/// Problema del nome scelto in una rinomina, da mostrare sotto il campo.
pub(crate) fn name_problem(name: &str) -> Option<&'static str> {
    let n = name.trim();
    if n.is_empty() {
        Some("Il nome non può essere vuoto.")
    } else if n.contains('/') || n.contains('\\') {
        Some("Il nome non può contenere / o \\.")
    } else if n.starts_with('.') {
        Some("Il nome non può iniziare con un punto.")
    } else {
        None
    }
}

/// Carica i file nella cartella `prefix` della stanza, con l'avanzamento in `percent`.
async fn upload_into(
    store: Store,
    rid: String,
    prefix: String,
    files: Vec<dioxus::html::FileData>,
    mut uploading: Signal<usize>,
    mut percent: Signal<Option<u8>>,
) {
    for file in files {
        uploading += 1;
        let name = file.name();
        let ct = file.content_type();
        let path = format!("{prefix}{name}");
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
}

/// Menu col clic destro su un file o una cartella.
#[derive(Clone, Debug, PartialEq)]
struct FileMenu {
    entry: FileEntry,
    x: f64,
    y: f64,
}

#[component]
pub fn Files(room_id: String) -> Element {
    let store = use_context::<Store>();
    let mut prefix = use_signal(String::new);
    let mut new_folder = use_signal(String::new);
    let mut show_new_folder = use_signal(|| false);
    let uploading = use_signal(|| 0usize);
    // Avanzamento del file in caricamento (percentuale).
    let percent = use_signal(|| None::<u8>);
    let mut confirm_delete = use_signal(|| None::<String>);
    // Rinomina in corso: percorso della voce e nome nel campo.
    let mut renaming = use_signal(|| None::<(String, String)>);
    let mut rename_busy = use_signal(|| false);
    let mut menu = use_signal(|| None::<FileMenu>);
    let mut dragging = use_signal(|| false);

    let mut preview = use_signal(|| None::<FileEntry>);
    let power = crate::ui::use_rights(room_id.clone()).power;
    let me = crate::ui::user::my_id(&store);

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
        let (rid, files, p) = (up_rid.clone(), evt.files(), prefix.peek().clone());
        spawn(async move {
            upload_into(store, rid, p, files, uploading, percent).await;
            listing.restart();
        });
    };
    // File trascinati sulla pagina: finiscono nella cartella aperta.
    let drop_rid = room_id.clone();
    let on_drop = move |evt: DragEvent| {
        evt.prevent_default();
        dragging.set(false);
        let (rid, files, p) = (drop_rid.clone(), evt.files(), prefix.peek().clone());
        if files.is_empty() {
            return;
        }
        if !can_upload(&p, power) {
            store.set_error("Gli ospiti possono caricare file solo nella chat.".to_string());
            return;
        }
        spawn(async move {
            upload_into(store, rid, p, files, uploading, percent).await;
            listing.restart();
        });
    };

    let rn_rid = room_id.clone();
    let do_rename = use_callback(move |entry: FileEntry| {
        let Some((path, name)) = renaming.peek().clone() else {
            return;
        };
        if path != entry.path {
            return;
        }
        let name = name.trim().to_string();
        if name_problem(&name).is_some() {
            return;
        }
        let to = renamed_path(&entry, &name);
        if to == entry.path {
            renaming.set(None);
            return;
        }
        let rid = rn_rid.clone();
        rename_busy.set(true);
        spawn(async move {
            let ok = store
                .report(store.api().rename_path(&rid, &entry.path, &to).await)
                .is_some();
            rename_busy.set(false);
            if ok {
                renaming.set(None);
                listing.restart();
            }
        });
    });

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

    let folder_label = crumbs
        .last()
        .map(|(s, _)| s.clone())
        .unwrap_or_else(|| "Tutti i file".into());
    let menu_rid = room_id.clone();
    rsx! {
        div { class: if dragging() { "page files-page dragging" } else { "page files-page" },
            ondragover: move |evt: DragEvent| {
                evt.prevent_default();
                if !dragging() {
                    dragging.set(true);
                }
            },
            ondragleave: move |evt: DragEvent| {
                // Si esce davvero solo lasciando la pagina, non passando su un figlio.
                let p = evt.client_coordinates();
                if p.x <= 0.0 || p.y <= 0.0 {
                    dragging.set(false);
                }
            },
            ondrop: on_drop,
            if dragging() {
                div { class: "drop-overlay", onmouseleave: move |_| dragging.set(false),
                    Icon { name: "upload" }
                    strong { "Rilascia per caricare" }
                    span { "I file finiscono in «{folder_label}»" }
                }
            }
            if let Some(m) = menu() {
                FileContextMenu {
                    room_id: menu_rid.clone(),
                    menu: m,
                    power,
                    me: me.clone(),
                    on_close: move |_| menu.set(None),
                    on_open: move |f: FileEntry| {
                        if f.is_dir { prefix.set(f.path.clone()) } else { preview.set(Some(f)) }
                    },
                    on_rename: move |f: FileEntry| {
                        confirm_delete.set(None);
                        renaming.set(Some((f.path.clone(), f.name.clone())));
                    },
                    on_delete: move |f: FileEntry| {
                        renaming.set(None);
                        confirm_delete.set(Some(f.path.clone()));
                    },
                }
            }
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
                    if power >= MEMBER_POWER {
                        button { class: "btn", onclick: move |_| show_new_folder.toggle(),
                            Icon { name: "folder-plus" } span { class: "hide-sm", "Nuova cartella" }
                        }
                    }
                    if can_upload(&prefix(), power) { label { class: "btn primary",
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
                    } }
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
                                        oncontextmenu: {
                                            let f = f.clone();
                                            move |e: MouseEvent| {
                                                e.prevent_default();
                                                let p = e.client_coordinates();
                                                menu.set(Some(FileMenu { entry: f.clone(), x: p.x, y: p.y }));
                                            }
                                        },
                                        td {
                                            if renaming().as_ref().is_some_and(|(p, _)| *p == f.path) {
                                                RenameField {
                                                    entry: f.clone(),
                                                    value: renaming().map(|(_, n)| n).unwrap_or_default(),
                                                    busy: rename_busy(),
                                                    oninput: move |v: String| {
                                                        let cur = renaming.peek().clone();
                                                        if let Some((p, _)) = cur { renaming.set(Some((p, v))); }
                                                    },
                                                    onsubmit: {
                                                        let f = f.clone();
                                                        move |_| do_rename.call(f.clone())
                                                    },
                                                    oncancel: move |_| renaming.set(None),
                                                }
                                            } else if f.is_dir {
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
                                            } else if renaming().as_ref().is_none_or(|(p, _)| *p != f.path) {
                                                if renamable(&f, power, &me) {
                                                    button { class: "icon-btn ghost sm", title: "Rinomina",
                                                        onclick: {
                                                            let f = f.clone();
                                                            move |_| renaming.set(Some((f.path.clone(), f.name.clone())))
                                                        },
                                                        Icon { name: "pencil" }
                                                    }
                                                }
                                                if deletable(&f, power, &me) {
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
                    }
                },
            }
        }
    }
}

/// Campo per il nuovo nome: Invio salva, Esc annulla. Per i file il nome (senza
/// l'estensione) è già selezionato, come in un file manager.
#[component]
fn RenameField(
    entry: FileEntry,
    value: String,
    busy: bool,
    oninput: EventHandler<String>,
    onsubmit: EventHandler<()>,
    oncancel: EventHandler<()>,
) -> Element {
    let problem = name_problem(&value);
    let stem = if entry.is_dir {
        entry.name.chars().count()
    } else {
        entry
            .name
            .rsplit_once('.')
            .filter(|(s, _)| !s.is_empty())
            .map_or(entry.name.chars().count(), |(s, _)| s.chars().count())
    };
    let id = format!("rename-{}", entry.path.len());
    let icon = if entry.is_dir { "folder" } else { "file" };
    rsx! {
        form { class: "rename-form",
            onsubmit: move |e: FormEvent| { e.prevent_default(); onsubmit.call(()); },
            div { class: "input-icon grow",
                Icon { name: icon }
                input { id: "{id}", class: "input", value: "{value}", disabled: busy,
                    "aria-label": "Nuovo nome di {entry.name}",
                    "aria-invalid": problem.is_some(),
                    onmounted: {
                        let id = id.clone();
                        move |_| {
                            document::eval(&format!(
                                "const i = document.getElementById({id:?}); if (i) {{ i.focus(); i.setSelectionRange(0, {stem}); }}"
                            ));
                        }
                    },
                    oninput: move |e| oninput.call(e.value()),
                    onkeydown: move |e: KeyboardEvent| if e.key() == Key::Escape { e.prevent_default(); oncancel.call(()) },
                }
            }
            button { r#type: "button", class: "btn ghost sm", disabled: busy, onclick: move |_| oncancel.call(()), "Annulla" }
            button { r#type: "submit", class: "btn primary sm", disabled: busy || problem.is_some(),
                if busy { Icon { name: "loader", class: "spin" } } "Rinomina"
            }
            if let Some(p) = problem {
                span { class: "field-error", "{p}" }
            }
        }
    }
}

/// Menu contestuale di un file o di una cartella (clic destro su una riga).
#[component]
fn FileContextMenu(
    room_id: String,
    menu: FileMenu,
    /// Livello di potere dell'utente nella stanza.
    power: i64,
    /// MXID dell'utente.
    me: String,
    on_close: EventHandler<()>,
    on_open: EventHandler<FileEntry>,
    on_rename: EventHandler<FileEntry>,
    on_delete: EventHandler<FileEntry>,
) -> Element {
    let store = use_context::<Store>();
    let f = menu.entry.clone();
    let style = format!(
        "left: min({}px, calc(100vw - 15rem)); top: max(.5rem, min({}px, calc(100vh - 14rem)));",
        menu.x, menu.y
    );
    let (f1, f2, f3) = (f.clone(), f.clone(), f.clone());
    let open_icon = if f.is_dir { "folder" } else { "eye" };
    let (rid, path) = (room_id.clone(), f.path.clone());
    rsx! {
        div { class: "menu-backdrop",
            onclick: move |_| on_close.call(()),
            oncontextmenu: move |e| { e.prevent_default(); on_close.call(()); },
        }
        div { class: "context-menu", role: "menu", style: "{style}",
            onkeydown: move |e: KeyboardEvent| if e.key() == Key::Escape { on_close.call(()) },
            div { class: "context-menu-head",
                span { class: "list-meta",
                    strong { class: "truncate", "{f.name}" }
                    span { if f.is_dir { "Cartella" } else { "{human_size(f.size)}" } }
                }
            }
            button { r#type: "button", class: "menu-item", role: "menuitem",
                onmounted: move |e| async move { let _ = e.set_focus(true).await; },
                onclick: move |_| { on_close.call(()); on_open.call(f1.clone()); },
                Icon { name: open_icon }
                if f.is_dir { "Apri" } else { "Anteprima" }
            }
            if !f.is_dir {
                button { r#type: "button", class: "menu-item", role: "menuitem",
                    onclick: move |_| {
                        on_close.call(());
                        let (rid, path) = (rid.clone(), path.clone());
                        // Il menu si smonta chiudendosi: il task non deve dipendere da lui.
                        dioxus::core::spawn_forever(async move {
                            if let Some(u) = store.report(store.api().download_url(&rid, &path, false).await) {
                                open_url(&u);
                            }
                        });
                    },
                    Icon { name: "download" } "Scarica"
                }
            }
            if renamable(&f, power, &me) {
                button { r#type: "button", class: "menu-item", role: "menuitem",
                    onclick: move |_| { on_close.call(()); on_rename.call(f2.clone()); },
                    Icon { name: "pencil" } "Rinomina"
                }
            }
            if deletable(&f, power, &me) {
                div { class: "menu-sep" }
                button { r#type: "button", class: "menu-item danger", role: "menuitem",
                    onclick: move |_| { on_close.call(()); on_delete.call(f3.clone()); },
                    Icon { name: "trash" } "Elimina"
                }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(path: &str, is_dir: bool) -> FileEntry {
        FileEntry {
            path: path.into(),
            name: path
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .unwrap()
                .into(),
            is_dir,
            size: 0,
            last_modified: None,
            owner: None,
        }
    }

    fn file(path: &str) -> FileEntry {
        entry(path, path.ends_with('/'))
    }

    #[test]
    fn rinomina() {
        assert_eq!(renamed_path(&entry("a/b.txt", false), "c.txt"), "a/c.txt");
        assert_eq!(renamed_path(&entry("b.txt", false), "c.txt"), "c.txt");
        assert_eq!(
            renamed_path(&entry("a/foto/", true), "immagini"),
            "a/immagini/"
        );
        assert!(name_problem("x/y").is_some());
        assert!(name_problem(".env").is_some());
        assert!(name_problem("  ").is_some());
        assert!(name_problem("nuovo nome.pdf").is_none());
        assert!(!renamable(&file("__chat/x.png"), 100, "@io:x"));
        assert!(!renamable(&file("__chat/"), 100, "@io:x"));
        assert!(!renamable(&file("__posts/x.png"), 100, "@io:x"));
        assert!(renamable(&file("docs/__chat.txt"), 0, "@io:x"));
        assert!(!renamable(&file("docs/a.txt"), -10, "@io:x"));
    }

    #[test]
    fn permessi_sui_file() {
        assert!(deletable(&file("docs/a.txt"), 0, "@io:x"));
        assert!(!deletable(&file("docs/a.txt"), -10, "@io:x"));
        assert!(!deletable(&file("__chat/a.png"), 0, "@io:x"));
        assert!(!deletable(&file("__posts/"), 0, "@io:x"));
        assert!(deletable(&file("__chat/a.png"), 50, "@io:x"));
        assert!(can_upload("__chat/", -10));
        assert!(!can_upload("", -10));
        assert!(!can_upload("__soundboard/", -10));
        assert!(can_upload("docs/", 0));
    }

    #[test]
    fn suoni_solo_di_chi_li_carica() {
        let mut f = file("__soundboard/a.mp3");
        let both =
            |f: &FileEntry, power| (renamable(f, power, "@io:x"), deletable(f, power, "@io:x"));
        assert_eq!(both(&f, 50), (false, false));
        assert_eq!(both(&f, 100), (true, true));
        f.owner = Some("@io:x".into());
        assert_eq!(both(&f, 0), (true, true));
        assert_eq!(both(&f, -10), (false, false));
        let dir = file("__soundboard/");
        assert_eq!(both(&dir, 50), (false, false));
        assert_eq!(both(&dir, 100), (false, true));
    }
}
