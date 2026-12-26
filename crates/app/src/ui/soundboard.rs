//! Soundboard delle chiamate (come su Discord): suoni inclusi nell'app più quelli della
//! stanza, caricati dagli utenti nella cartella `__soundboard` (MP3, al massimo 10 s).
//! Un clic manda il suono a tutti i partecipanti (e lo suona subito anche qui); ognuno lo
//! sente col proprio volume e può silenziare la soundboard. Un secondo clic sullo stesso
//! suono mentre suona lo ferma per tutti. Chi ha caricato un suono e i proprietari della
//! stanza possono rinominarlo ed eliminarlo («Modifica»).
use dioxus::prelude::*;
use serde::Deserialize;
use serde_json::json;
use shared::FileEntry;

use crate::{
    store::Store,
    ui::{call::js, files::name_problem, icons::Icon},
};

/// Cartella della stanza con i suoni caricati dagli utenti.
const FOLDER: &str = shared::SOUNDBOARD_FOLDER;
/// Cartella (nascosta) delle voci di `/say`.
const SPEECH_FOLDER: &str = "__chat/.say";
/// Durata massima di un suono caricato.
const MAX_SECONDS: f64 = 10.0;
/// Dimensione massima di un suono caricato.
const MAX_BYTES: usize = 1 << 20;
/// Pausa minima tra due suoni dello stesso utente (contro lo spam).
const COOLDOWN_MS: u64 = 1500;

/// Suoni inclusi nell'app: `assets/soundboard/<id>/<id>.mp3`, con il titolo in
/// `info.json` accanto.
const BUILTIN: &[(&str, &str)] = &[
    ("ack", include_str!("../../assets/soundboard/ack/info.json")),
    (
        "among-us-role-reveal-sound",
        include_str!("../../assets/soundboard/among-us-role-reveal-sound/info.json"),
    ),
    (
        "bruh-sound-effect_WstdzdM",
        include_str!("../../assets/soundboard/bruh-sound-effect_WstdzdM/info.json"),
    ),
    (
        "dry-fart",
        include_str!("../../assets/soundboard/dry-fart/info.json"),
    ),
    (
        "fahhhhhhhhhhhhhh",
        include_str!("../../assets/soundboard/fahhhhhhhhhhhhhh/info.json"),
    ),
    (
        "get-out",
        include_str!("../../assets/soundboard/get-out/info.json"),
    ),
    (
        "giga-chad",
        include_str!("../../assets/soundboard/giga-chad/info.json"),
    ),
    (
        "goofy",
        include_str!("../../assets/soundboard/goofy/info.json"),
    ),
    (
        "hub-intro-sound",
        include_str!("../../assets/soundboard/hub-intro-sound/info.json"),
    ),
    (
        "metal-pipe-clang",
        include_str!("../../assets/soundboard/metal-pipe-clang/info.json"),
    ),
    (
        "sad-violin",
        include_str!("../../assets/soundboard/sad-violin/info.json"),
    ),
    (
        "samsung-bass-boosted-alarm",
        include_str!("../../assets/soundboard/samsung-bass-boosted-alarm/info.json"),
    ),
];

#[derive(Deserialize)]
struct Info {
    title: String,
}

/// (id, titolo) dei suoni inclusi.
fn builtin() -> Vec<(&'static str, String)> {
    BUILTIN
        .iter()
        .map(|(id, info)| {
            let title = serde_json::from_str::<Info>(info)
                .map(|i| i.title)
                .unwrap_or_else(|_| id.to_string());
            (*id, title)
        })
        .collect()
}

/// Nome leggibile di un file della stanza (`risata_forte.mp3` → `risata forte`).
fn title_of(name: &str) -> String {
    name.trim_end_matches(".mp3")
        .trim_end_matches(".MP3")
        .replace(['_', '-'], " ")
}

/// Manda il suono a tutti e lo suona anche qui, oppure lo ferma se stava già suonando.
/// `true` se ora suona.
async fn send(msg: serde_json::Value) -> Result<bool, String> {
    #[cfg(all(feature = "desktop", target_os = "linux"))]
    {
        // Prima la parte locale (suono o stop), poi lo stesso messaggio agli altri.
        let out = js(&format!("return window.faxCall.localSound({msg});")).await?;
        crate::rtc::send_sound(out.to_string());
        Ok(out["t"] == "sb")
    }
    #[cfg(not(all(feature = "desktop", target_os = "linux")))]
    {
        js(&format!("return await window.faxCall.sendSound({msg});"))
            .await
            .map(|v| v == "playing")
    }
}

/// Legge `text` ad alta voce nella chiamata in corso (`/say`). Per gli altri è un suono della
/// soundboard, quindi lo sentono anche le versioni vecchie dell'app (fino a 10 s).
pub async fn say(store: Store, text: &str) -> anyhow::Result<()> {
    let in_call = || store.call.peek().ready_room();
    let not_in_call = || anyhow::anyhow!("non sei più in chiamata");
    let api = store.api();
    let bytes = api.speech(text).await?;
    let rid = in_call().ok_or_else(not_in_call)?;
    // In `__chat` possono caricare anche gli ospiti; le voci che iniziano con `.` sono
    // nascoste nella scheda File.
    let path = crate::matrix::attachment_path(&rid, SPEECH_FOLDER, "voce.mp3", &bytes);
    api.upload_file(&rid, &path, Some("audio/mpeg".into()), bytes)
        .await?;
    let url = store
        .media_url(&rid, &path, false)
        .await
        .ok_or_else(|| anyhow::anyhow!("audio non disponibile"))?;
    // Mentre si preparava la voce si può essere usciti o passati a un'altra chiamata.
    if in_call().as_deref() != Some(rid.as_str()) {
        return Err(not_in_call());
    }
    let me = store.client().user_id().map(|u| u.to_string());
    let msg = json!({
        "t": "sb", "url": url, "key": path, "name": text, "from": me, "say": true,
    });
    send(msg).await.map(|_| ()).map_err(anyhow::Error::msg)
}

/// Aspetta che il proprio suono `key` finisca (o venga fermato).
async fn ended(from: &str, key: &str) {
    let (from, key) = (json!(from), json!(key));
    let _ = js(&format!(
        "return await window.faxCall.soundEnded({from}, {key});"
    ))
    .await;
}

/// Chiamate native: i suoni degli altri arrivano dal motore e si suonano nella pagina.
#[cfg(all(feature = "desktop", target_os = "linux"))]
pub async fn forward_native(store: Store, room_id: String) {
    let mut rx = crate::rtc::sounds();
    loop {
        match rx.recv().await {
            Ok(msg) => {
                if !store.call.peek().is_in(&room_id) {
                    break;
                }
                if serde_json::from_str::<serde_json::Value>(&msg).is_ok() {
                    let _ = js(&format!("return window.faxCall.playSound({msg});")).await;
                }
            }
            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
            Err(_) => break,
        }
    }
}

/// Icona di un pulsante della soundboard: stop se il suono sta suonando.
fn icon_for(playing: bool) -> &'static str {
    if playing { "square" } else { "volume" }
}

/// Durata in secondi di un MP3, decodificato dalla pagina (`None` se non è audio).
async fn duration_of(bytes: &[u8]) -> Option<f64> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let url = format!("data:audio/mpeg;base64,{}", STANDARD.encode(bytes));
    js(&format!(
        r#"return await new Promise((res) => {{
  const a = new Audio();
  a.preload = "metadata";
  a.onloadedmetadata = () => res(isFinite(a.duration) ? a.duration : null);
  a.onerror = () => res(null);
  setTimeout(() => res(null), 5000);
  a.src = {};
}});"#,
        serde_json::to_string(&url).ok()?
    ))
    .await
    .ok()?
    .as_f64()
}

/// Un suono della stanza in modifica: nome nuovo ed eliminazione (con conferma).
#[component]
fn SoundEditor(room_id: String, sound: FileEntry, on_change: EventHandler<()>) -> Element {
    let store = use_context::<Store>();
    let old = title_of(&sound.name);
    let mut title = use_signal(|| old.clone());
    let mut busy = use_signal(|| false);
    let mut confirm = use_signal(|| false);
    let changed = title.read().trim() != old;
    let problem = name_problem(&title.read());
    let (rid, path) = (room_id.clone(), sound.path.clone());
    let rename = move |e: FormEvent| {
        e.prevent_default();
        if busy() || !changed || problem.is_some() {
            return;
        }
        let (rid, path) = (rid.clone(), path.clone());
        let to = format!("{FOLDER}/{}.mp3", title.peek().trim());
        busy.set(true);
        spawn(async move {
            let ok = store.report(store.api().rename_path(&rid, &path, &to).await);
            busy.set(false);
            if ok.is_some() {
                on_change.call(());
            }
        });
    };
    let delete = move |_| {
        let (rid, path) = (room_id.clone(), sound.path.clone());
        busy.set(true);
        spawn(async move {
            let ok = store.report(store.api().delete_path(&rid, &path).await);
            busy.set(false);
            confirm.set(false);
            if ok.is_some() {
                on_change.call(());
            }
        });
    };
    rsx! {
        form { class: "sound-edit", onsubmit: rename,
            if confirm() {
                span { class: "sound-edit-ask", "Eliminare «{old}»?" }
                button { r#type: "button", class: "btn ghost sm", disabled: busy(),
                    onclick: move |_| confirm.set(false), "Annulla" }
                button { r#type: "button", class: "btn danger sm", disabled: busy(), onclick: delete, "Elimina" }
            } else {
                input { class: "input", value: "{title}", disabled: busy(), maxlength: 60,
                    "aria-label": "Nome di «{old}»", "aria-invalid": problem.is_some(),
                    title: problem.unwrap_or_default(),
                    oninput: move |e| title.set(e.value()) }
                button { r#type: "submit", class: "icon-btn ghost sm", title: "Salva il nome",
                    disabled: busy() || !changed || problem.is_some(),
                    if busy() { Icon { name: "loader", class: "spin" } } else { Icon { name: "check" } }
                }
                button { r#type: "button", class: "icon-btn ghost sm danger-hover", title: "Elimina il suono",
                    disabled: busy(), onclick: move |_| confirm.set(true), Icon { name: "trash" } }
            }
        }
    }
}

/// Pannello della soundboard, sopra i controlli della chiamata.
#[component]
pub fn Soundboard(room_id: String, on_close: EventHandler<()>) -> Element {
    let store = use_context::<Store>();
    let mut muted = use_signal(|| false);
    let mut volume = use_signal(|| 80u32);
    let mut uploading = use_signal(|| false);
    let mut last_sent = use_signal(|| 0u64);
    // Il proprio suono in corso (chiave), per mostrarlo attivo e fermarlo al secondo clic.
    let mut playing = use_signal(|| None::<String>);
    // Preferenze della soundboard (salvate con quelle delle chiamate).
    use_hook(move || {
        spawn(async move {
            if let Ok(p) = js("return window.faxCall ? window.faxCall.prefs() : null").await {
                muted.set(p["soundboardMuted"].as_bool().unwrap_or(false));
                volume.set(p["soundboardVolume"].as_u64().unwrap_or(80) as u32);
            }
        });
    });
    let rid = room_id.clone();
    let mut custom = use_resource(move || {
        let rid = rid.clone();
        async move {
            let list = store
                .api()
                .list_files(&rid, &format!("{FOLDER}/"))
                .await
                .ok()?;
            Some(
                list.entries
                    .into_iter()
                    .filter(|e| !e.is_dir && e.name.to_lowercase().ends_with(".mp3"))
                    .collect::<Vec<_>>(),
            )
        }
    });

    let set_pref = move |patch: serde_json::Value| {
        spawn(async move {
            let _ = crate::ui::call::backend::set_prefs(&patch.to_string()).await;
        });
    };
    let mut play = move |msg: serde_json::Value| {
        let key = msg["key"].as_str().unwrap_or_default().to_string();
        let from = msg["from"].as_str().unwrap_or_default().to_string();
        // Fermare il proprio suono non ha pausa minima: solo farne partire uno nuovo.
        let stopping = playing.peek().as_deref() == Some(key.as_str());
        let now = crate::net::now_ms();
        if !stopping {
            if now.saturating_sub(*last_sent.peek()) < COOLDOWN_MS {
                return;
            }
            last_sent.set(now);
        }
        spawn(async move {
            match send(msg).await {
                Ok(true) => {
                    playing.set(Some(key.clone()));
                    ended(&from, &key).await;
                    if playing.peek().as_deref() == Some(key.as_str()) {
                        playing.set(None);
                    }
                }
                Ok(false) => playing.set(None),
                Err(e) => store.set_error(format!("Suono non inviato: {e}")),
            }
        });
    };
    let me = crate::ui::user::my_id(&store);
    let power = crate::ui::use_rights(room_id.clone()).power;
    let mut editing = use_signal(|| false);

    let up_rid = room_id.clone();
    let on_upload = move |evt: FormEvent| {
        let Some(file) = evt.files().into_iter().next() else {
            return;
        };
        let rid = up_rid.clone();
        uploading.set(true);
        spawn(async move {
            let res: Result<(), String> = async {
                let name = file.name();
                if !name.to_lowercase().ends_with(".mp3") {
                    return Err("serve un file MP3".into());
                }
                let bytes = file.read_bytes().await.map_err(|e| e.to_string())?;
                if bytes.len() > MAX_BYTES {
                    return Err("il file supera 1 MB".into());
                }
                match duration_of(&bytes).await {
                    None => return Err("il file non è un audio MP3 valido".into()),
                    Some(d) if d > MAX_SECONDS + 0.05 => {
                        return Err(format!("il suono dura {d:.1} s, il massimo è 10 s"));
                    }
                    _ => {}
                }
                let api = store.api();
                let taken: Vec<String> = api
                    .list_files(&rid, &format!("{FOLDER}/"))
                    .await
                    .map(|l| l.entries.into_iter().map(|e| e.name).collect())
                    .unwrap_or_default();
                let name = crate::ui::chat::unique_name(&name, &taken);
                api.upload_file(
                    &rid,
                    &format!("{FOLDER}/{name}"),
                    Some("audio/mpeg".into()),
                    bytes.to_vec(),
                )
                .await
                .map_err(|e| format!("{e:#}"))
            }
            .await;
            if let Err(e) = res {
                store.set_error(format!("Suono non caricato: {e}"));
            }
            uploading.set(false);
            custom.restart();
        });
    };

    let builtins = builtin();
    let room_sounds = custom.read().clone().flatten().unwrap_or_default();
    let editable: Vec<_> = room_sounds
        .iter()
        .filter(|s| shared::can_edit_sound(s.owner.as_deref(), &me, power))
        .cloned()
        .collect();
    // Eliminato l'ultimo suono modificabile si torna alla griglia.
    let edit = editing() && !editable.is_empty();
    let (edit_icon, edit_label) = if edit {
        ("check", "Fine")
    } else {
        ("pencil", "Modifica")
    };
    rsx! {
        div { class: "popover-backdrop", onclick: move |_| on_close.call(()) }
        div { class: "soundboard", role: "dialog", aria_label: "Soundboard",
            onkeydown: move |e: KeyboardEvent| if e.key() == Key::Escape { on_close.call(()) },
            div { class: "soundboard-head",
                strong { "Soundboard" }
                label { class: "switch-inline", title: "Non sentire i suoni della soundboard",
                    input { r#type: "checkbox", checked: muted(),
                        onchange: move |e| {
                            let v = e.checked();
                            muted.set(v);
                            set_pref(json!({ "soundboardMuted": v }));
                        } }
                    span { "Silenzia" }
                }
                button { r#type: "button", class: "icon-btn ghost sm", title: "Chiudi",
                    onclick: move |_| on_close.call(()), Icon { name: "x" } }
            }
            label { class: "soundboard-volume",
                Icon { name: "volume" }
                input { r#type: "range", min: 0, max: 100, value: "{volume}", disabled: muted(),
                    aria_label: "Volume della soundboard",
                    oninput: move |e| { if let Ok(v) = e.value().parse() { volume.set(v); } },
                    onchange: move |e| {
                        if let Ok(v) = e.value().parse::<u32>() { set_pref(json!({ "soundboardVolume": v })); }
                    } }
                span { class: "muted small", "{volume}%" }
            }
            div { class: "soundboard-scroll",
                div { class: "nav-label", span { "Predefiniti" } }
                div { class: "sound-grid",
                    for (id , title) in builtins {
                        button { key: "{id}", r#type: "button",
                            class: if playing().as_deref() == Some(id) { "sound-btn playing" } else { "sound-btn" },
                            title: if playing().as_deref() == Some(id) { format!("Ferma «{title}»") } else { format!("Suona «{title}» per tutti") },
                            onclick: {
                                let (me, title) = (me.clone(), title.clone());
                                move |_| play(json!({ "t": "sb", "id": id, "key": id, "name": title, "from": me }))
                            },
                            Icon { name: icon_for(playing().as_deref() == Some(id)) }
                            span { "{title}" }
                        }
                    }
                }
                div { class: "nav-label",
                    span { "Della stanza" }
                    if !editable.is_empty() {
                        button { r#type: "button", class: "btn ghost sm", aria_pressed: "{edit}",
                            title: "Rinomina o elimina i suoni che puoi modificare",
                            onclick: move |_| editing.set(!edit),
                            Icon { name: edit_icon } {edit_label}
                        }
                    }
                }
                if edit {
                    div { class: "sound-edit-list",
                        for s in editable {
                            SoundEditor { key: "{s.path}", room_id: room_id.clone(), sound: s,
                                on_change: move |_| custom.restart() }
                        }
                    }
                } else {
                div { class: "sound-grid",
                    for (path , name) in room_sounds.into_iter().map(|s| (s.path, s.name)) {
                        button { key: "{path}", r#type: "button",
                            class: if playing().as_deref() == Some(path.as_str()) { "sound-btn custom playing" } else { "sound-btn custom" },
                            title: if playing().as_deref() == Some(path.as_str()) { format!("Ferma «{}»", title_of(&name)) } else { format!("Suona «{}» per tutti", title_of(&name)) },
                            onclick: {
                                let (rid, me) = (room_id.clone(), me.clone());
                                let (path, name) = (path.clone(), title_of(&name));
                                move |_| {
                                    let (rid, path, name, me) = (rid.clone(), path.clone(), name.clone(), me.clone());
                                    // Lo stop non ha bisogno dell'URL (la chiave è il percorso).
                                    if playing.peek().as_deref() == Some(path.as_str()) {
                                        play(json!({ "t": "sb", "key": path, "name": name, "from": me }));
                                        return;
                                    }
                                    spawn(async move {
                                        match store.media_url(&rid, &path, false).await {
                                            Some(url) => play(json!({ "t": "sb", "url": url, "key": path, "name": name, "from": me })),
                                            None => store.set_error("Suono non disponibile"),
                                        }
                                    });
                                }
                            },
                            Icon { name: icon_for(playing().as_deref() == Some(path.as_str())) }
                            span { "{title_of(&name)}" }
                        }
                    }
                    label { class: "sound-btn add", title: "Carica un MP3 di al massimo 10 secondi",
                        if uploading() { Icon { name: "loader", class: "spin" } } else { Icon { name: "plus" } }
                        span { "Aggiungi" }
                        input { r#type: "file", accept: ".mp3,audio/mpeg", class: "sr-only",
                            disabled: uploading(), onchange: on_upload }
                    }
                }
                }
                p { class: "hint", "MP3 fino a 10 secondi. Un suono lo rinominano o eliminano chi l'ha caricato e i proprietari della stanza." }
            }
        }
    }
}
