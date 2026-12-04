//! Impostazioni dell'utente: profilo, aspetto, password e sessioni attive.
use dioxus::{core::Task, prelude::*};
use serde::{Deserialize, Serialize};

use crate::{
    matrix,
    store::Store,
    ui::{
        format_day, format_ts,
        icons::{Avatar, Icon},
        short_name,
    },
};

/// Lunghezza minima della nuova password (come per gli account creati dagli admin).
const MIN_PASSWORD: usize = 10;

#[component]
pub fn SettingsPage() -> Element {
    rsx! {
        div { class: "page settings scroll",
            div { class: "page-head",
                div {
                    h2 { "Impostazioni" }
                    p { class: "muted", "Il tuo profilo, l'aspetto dell'app e la sicurezza dell'account." }
                }
            }
            div { class: "settings-stack",
                ProfileCard {}
                AppearanceCard {}
                CallSettingsCard {}
                PasswordCard {}
                SessionsCard {}
                LogoutCard {}
            }
        }
    }
}

/// Conferma breve accanto al pulsante dopo un salvataggio riuscito.
#[component]
fn Saved(text: &'static str) -> Element {
    rsx! { span { class: "saved-hint", Icon { name: "check" } "{text}" } }
}

#[component]
fn ProfileCard() -> Element {
    let mut store = use_context::<Store>();
    let me = store
        .client
        .read()
        .as_ref()
        .and_then(|c| c.user_id().map(|u| u.to_string()))
        .unwrap_or_default();
    let is_admin = store.api.read().as_ref().is_some_and(|a| a.is_admin());
    let current = store.display_name.read().clone().unwrap_or_default();
    let mut name = use_signal(|| current.clone());
    let mut busy = use_signal(|| false);
    let mut saved = use_signal(|| false);
    // Il nome può arrivare dal server dopo il montaggio: allinea il campo finché non è stato toccato.
    let mut touched = use_signal(|| false);
    use_effect(move || {
        let n = store.display_name.read().clone().unwrap_or_default();
        if !*touched.peek() {
            name.set(n);
        }
    });

    let changed = name().trim() != current.trim();
    let preview = if name().trim().is_empty() {
        short_name(&me)
    } else {
        name().trim().to_string()
    };

    let save = move |evt: FormEvent| {
        evt.prevent_default();
        busy.set(true);
        saved.set(false);
        spawn(async move {
            let new = name().trim().to_string();
            let client = store.client();
            if store
                .report(matrix::set_display_name(&client, &new).await)
                .is_some()
            {
                store.display_name.set(Some(new).filter(|s| !s.is_empty()));
                touched.set(false);
                saved.set(true);
            }
            busy.set(false);
        });
    };

    rsx! {
        form { class: "card", onsubmit: save,
            div { class: "card-head",
                h3 { Icon { name: "user" } " Profilo" }
                p { class: "muted", "Come ti vedono gli altri nelle stanze e nei messaggi diretti." }
            }
            div { class: "profile-row",
                Avatar { seed: me.clone(), label: preview.clone(), size: "lg" }
                div { class: "list-meta",
                    strong { "{preview}" }
                    span { "{me}" }
                }
                if is_admin { span { class: "pill primary", "Admin" } }
            }
            div { class: "field",
                label { r#for: "sn", "Nome visualizzato" }
                input { id: "sn", class: "input", value: "{name}", maxlength: 64,
                    placeholder: short_name(&me),
                    oninput: move |e| { name.set(e.value()); touched.set(true); saved.set(false); } }
                span { class: "hint", "Lascialo vuoto per usare il nome utente." }
            }
            div { class: "field",
                label { r#for: "sm", "ID Matrix" }
                input { id: "sm", class: "input", value: "{me}", readonly: true }
            }
            div { class: "card-foot",
                if saved() { Saved { text: "Profilo aggiornato" } }
                button { r#type: "submit", class: "btn primary", disabled: busy() || !changed,
                    if busy() { Icon { name: "loader", class: "spin" } "Salvataggio…" } else { "Salva" }
                }
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum ThemeMode {
    Light,
    Dark,
    System,
}

impl ThemeMode {
    fn js(self) -> &'static str {
        match self {
            ThemeMode::Light => "light",
            ThemeMode::Dark => "dark",
            ThemeMode::System => "system",
        }
    }
}

#[component]
fn AppearanceCard() -> Element {
    let store = use_context::<Store>();
    let mut mode = use_signal(|| ThemeMode::System);
    use_hook(move || {
        spawn(async move {
            if let Ok(v) =
                document::eval("return window.faxTheme ? window.faxTheme.mode() : 'system'").await
            {
                mode.set(match v.as_str() {
                    Some("light") => ThemeMode::Light,
                    Some("dark") => ThemeMode::Dark,
                    _ => ThemeMode::System,
                });
            }
        });
    });

    let mut pick = move |m: ThemeMode| {
        mode.set(m);
        let mut dark = store.dark;
        spawn(async move {
            let js = format!("return window.faxTheme.set('{}')", m.js());
            if let Ok(v) = document::eval(&js).await {
                dark.set(v.as_bool().unwrap_or(false));
            }
        });
    };

    let options = [
        (ThemeMode::Light, "sun", "Chiaro"),
        (ThemeMode::Dark, "moon", "Scuro"),
        (ThemeMode::System, "monitor", "Sistema"),
    ];

    rsx! {
        div { class: "card",
            div { class: "card-head",
                h3 { Icon { name: "palette" } " Aspetto" }
                p { class: "muted", "Il tema vale solo su questo dispositivo." }
            }
            div { class: "theme-picker", role: "radiogroup",
                for (m, icon, label) in options {
                    button { key: "{label}", r#type: "button", role: "radio",
                        class: if mode() == m { "theme-option active" } else { "theme-option" },
                        "aria-checked": mode() == m,
                        onclick: move |_| pick(m),
                        span { class: "theme-swatch {m.js()}" }
                        span { class: "theme-label", Icon { name: icon } "{label}" }
                    }
                }
            }
        }
    }
}

/// Preferenze delle chiamate, salvate da `call.js` (localStorage) su questo dispositivo.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct CallPrefs {
    audio_input: String,
    video_input: String,
    audio_output: String,
    echo_cancellation: bool,
    noise_suppression: bool,
    auto_gain_control: bool,
    volume: u32,
    join_mic: bool,
    join_cam: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
struct MediaDevice {
    id: String,
    label: String,
}

/// Dispositivi visti dal browser (o dalla webview).
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
struct MediaDevices {
    supported: bool,
    /// I nomi sono visibili solo dopo aver concesso l'accesso a microfono/camera.
    labels: bool,
    /// Si può scegliere l'uscita audio (`setSinkId`).
    sinks: bool,
    audioinput: Vec<MediaDevice>,
    videoinput: Vec<MediaDevice>,
    audiooutput: Vec<MediaDevice>,
}

async fn load_devices(ask: bool) -> Result<MediaDevices, String> {
    let v = crate::ui::call::backend::devices(ask).await?;
    let mut d: MediaDevices = serde_json::from_value(v).map_err(|e| e.to_string())?;
    // Gli id fanno da chiave delle `<option>`: un doppione manda in panico il diff di
    // Dioxus. WebKitGTK può elencare lo stesso dispositivo più volte.
    for list in [&mut d.audioinput, &mut d.videoinput, &mut d.audiooutput] {
        let mut seen = std::collections::HashSet::new();
        list.retain(|x| seen.insert(x.id.clone()));
    }
    Ok(d)
}

#[component]
fn CallSettingsCard() -> Element {
    let store = use_context::<Store>();
    let mut prefs = use_signal(|| None::<CallPrefs>);
    let mut devices = use_signal(MediaDevices::default);
    let mut asking = use_signal(|| false);
    // Prova del microfono: task che riceve il livello, e livello corrente (0..1).
    let mut mic_task = use_signal(|| None::<Task>);
    let mut level = use_signal(|| 0.0f64);

    use_hook(move || {
        spawn(async move {
            if let Ok(v) =
                crate::ui::call::js("return window.faxCall ? window.faxCall.prefs() : null").await
                && let Ok(p) = serde_json::from_value::<CallPrefs>(v)
            {
                prefs.set(Some(p));
            }
            match load_devices(false).await {
                Ok(d) => devices.set(d),
                Err(e) => store.set_error(format!("Dispositivi non disponibili: {e}")),
            }
        });
    });
    // Uscendo dalla pagina si spegne il microfono della prova.
    use_drop(move || {
        if mic_task.peek().is_some() {
            document::eval("window.faxCall && window.faxCall.stopMicTest()");
        }
    });

    // Salva una modifica; se si è in chiamata `call.js` la applica subito.
    let mut update = move |f: Box<dyn FnOnce(&mut CallPrefs)>| {
        let Some(mut p) = prefs() else { return };
        f(&mut p);
        prefs.set(Some(p.clone()));
        spawn(async move {
            let json = serde_json::to_string(&p).unwrap_or_default();
            if let Err(e) = crate::ui::call::backend::set_prefs(&json).await {
                store.set_error(format!("Impostazioni chiamate non salvate: {e}"));
            }
        });
    };

    let mut stop_test = move || {
        if let Some(t) = mic_task.take() {
            t.cancel();
            document::eval("window.faxCall.stopMicTest()");
        }
        level.set(0.0);
    };
    let mut start_test = move || {
        let task = spawn(async move {
            let mut ev = document::eval(
                "try { await window.faxCall.startMicTest((l) => dioxus.send(l)); }\
                 catch (e) { dioxus.send(String((e && e.message) || e)); }\
                 await new Promise(() => {});",
            );
            while let Ok(v) = ev.recv::<serde_json::Value>().await {
                match v {
                    serde_json::Value::Number(n) => level.set(n.as_f64().unwrap_or(0.0)),
                    other => {
                        store.set_error(format!(
                            "Microfono non disponibile: {}",
                            other.as_str().unwrap_or("errore sconosciuto")
                        ));
                        mic_task.set(None);
                        level.set(0.0);
                        break;
                    }
                }
            }
        });
        mic_task.set(Some(task));
    };

    let ask = move |_| {
        asking.set(true);
        spawn(async move {
            match load_devices(true).await {
                Ok(d) => devices.set(d),
                Err(e) => store.set_error(format!("Dispositivi non disponibili: {e}")),
            }
            asking.set(false);
        });
    };

    let Some(p) = prefs() else {
        return rsx! {
            div { class: "card",
                div { class: "card-head", h3 { Icon { name: "phone" } " Chiamate" } }
                div { class: "skeleton-row", span { class: "skeleton line" } }
            }
        };
    };
    let d = devices();
    let testing = mic_task.read().is_some();
    let bars = 16;
    let lit = (level() * bars as f64).round() as usize;

    rsx! {
        div { class: "card call-settings",
            div { class: "card-head",
                h3 { Icon { name: "phone" } " Chiamate" }
                p { class: "muted", "Dispositivi e audio delle chiamate, salvati su questo dispositivo. Le modifiche valgono subito, anche durante una chiamata." }
            }
            if !d.supported {
                div { class: "callout danger",
                    span { class: "callout-icon", Icon { name: "alert" } }
                    p { "Questo ambiente non dà accesso a microfono e camera." }
                }
            } else if !d.labels {
                div { class: "callout",
                    span { class: "callout-icon", Icon { name: "lock" } }
                    div { class: "callout-body",
                        strong { "Nomi dei dispositivi nascosti" }
                        span { "Consenti l'accesso a microfono e camera per vederli e sceglierli." }
                    }
                    button { class: "btn sm", disabled: asking(), onclick: ask,
                        if asking() { Icon { name: "loader", class: "spin" } } "Consenti accesso"
                    }
                }
            }

            h4 { class: "settings-sub", "Dispositivi" }
            div { class: "settings-pair",
                DeviceSelect { id: "cs-mic", label: "Microfono", icon: "mic", list: d.audioinput.clone(),
                    value: p.audio_input.clone(), fallback: "Microfono",
                    onchange: move |v: String| update(Box::new(move |p| p.audio_input = v)) }
                DeviceSelect { id: "cs-cam", label: "Camera", icon: "video", list: d.videoinput.clone(),
                    value: p.video_input.clone(), fallback: "Camera",
                    onchange: move |v: String| update(Box::new(move |p| p.video_input = v)) }
                if d.sinks {
                    DeviceSelect { id: "cs-out", label: "Uscita audio", icon: "volume", list: d.audiooutput.clone(),
                        value: p.audio_output.clone(), fallback: "Uscita",
                        onchange: move |v: String| update(Box::new(move |p| p.audio_output = v)) }
                }
                div { class: "field",
                    label { r#for: "cs-vol", "Volume delle chiamate ", span { class: "muted", "{p.volume}%" } }
                    input { id: "cs-vol", class: "range", r#type: "range", min: 0, max: 100, step: 5,
                        value: "{p.volume}",
                        oninput: move |e| {
                            let v = e.value().parse().unwrap_or(100);
                            update(Box::new(move |p| p.volume = v));
                        } }
                }
            }
            if !d.sinks {
                span { class: "hint", "L'uscita audio segue quella di sistema: qui non si può scegliere." }
            }

            div { class: "mic-test",
                div { class: "meter", "aria-hidden": "true",
                    for i in 0..bars {
                        span { key: "{i}", class: if i < lit { "on" } else { "" } }
                    }
                }
                button { class: if testing { "btn sm primary" } else { "btn sm" },
                    onclick: move |_| if testing { stop_test() } else { start_test() },
                    Icon { name: "mic" }
                    if testing { "Ferma prova" } else { "Prova microfono" }
                }
                button { class: "btn sm",
                    onclick: move |_| async move {
                        if let Err(e) = crate::ui::call::js("return await window.faxCall.testSpeaker()").await {
                            store.set_error(format!("Prova audio non riuscita: {e}"));
                        }
                    },
                    Icon { name: "volume" } "Prova audio"
                }
            }

            h4 { class: "settings-sub", "Elaborazione del microfono" }
            div { class: "switch-list",
                SwitchRow { title: "Riduzione del rumore", text: "Attenua ventole, tastiera e rumori di fondo.",
                    checked: p.noise_suppression,
                    onchange: move |v: bool| update(Box::new(move |p| p.noise_suppression = v)) }
                SwitchRow { title: "Cancellazione dell'eco", text: "Evita che gli altri sentano sé stessi dalle tue casse.",
                    checked: p.echo_cancellation,
                    onchange: move |v: bool| update(Box::new(move |p| p.echo_cancellation = v)) }
                SwitchRow { title: "Guadagno automatico", text: "Regola da solo il volume della tua voce.",
                    checked: p.auto_gain_control,
                    onchange: move |v: bool| update(Box::new(move |p| p.auto_gain_control = v)) }
            }

            h4 { class: "settings-sub", "Quando entri in una chiamata" }
            div { class: "switch-list",
                SwitchRow { title: "Microfono acceso", text: "Altrimenti entri silenziato.",
                    checked: p.join_mic,
                    onchange: move |v: bool| update(Box::new(move |p| p.join_mic = v)) }
                SwitchRow { title: "Camera accesa", text: "Si può sempre cambiare nella schermata d'ingresso.",
                    checked: p.join_cam,
                    onchange: move |v: bool| update(Box::new(move |p| p.join_cam = v)) }
            }
        }
    }
}

/// Selettore di un dispositivo; la voce vuota segue il predefinito di sistema.
#[component]
fn DeviceSelect(
    id: &'static str,
    label: &'static str,
    icon: &'static str,
    list: Vec<MediaDevice>,
    value: String,
    fallback: &'static str,
    onchange: EventHandler<String>,
) -> Element {
    // Un dispositivo salvato ma ora scollegato: resta visibile, così si capisce perché.
    let missing = !value.is_empty() && !list.iter().any(|d| d.id == value);
    rsx! {
        div { class: "field",
            label { r#for: id, "{label}" }
            div { class: "select-icon",
                Icon { name: icon }
                select { id: id, class: "input", value: "{value}",
                    onchange: move |e| onchange.call(e.value()),
                    option { value: "", selected: value.is_empty(), "Predefinito di sistema" }
                    for (i, d) in list.iter().enumerate() {
                        option { key: "{d.id}", value: "{d.id}", selected: d.id == value,
                            if d.label.is_empty() { "{fallback} {i + 1}" } else { "{d.label}" }
                        }
                    }
                    if missing {
                        option { value: "{value}", selected: true, "Dispositivo scollegato" }
                    }
                }
            }
        }
    }
}

#[component]
fn SwitchRow(
    title: &'static str,
    text: &'static str,
    checked: bool,
    onchange: EventHandler<bool>,
) -> Element {
    rsx! {
        label { class: "switch-row",
            span { class: "switch-text",
                strong { "{title}" }
                span { class: "muted", "{text}" }
            }
            input { r#type: "checkbox", class: "switch", checked: checked,
                onchange: move |e| onchange.call(e.checked()) }
        }
    }
}

#[component]
fn PasswordCard() -> Element {
    let store = use_context::<Store>();
    let mut current = use_signal(String::new);
    let mut new = use_signal(String::new);
    let mut confirm = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let mut saved = use_signal(|| false);

    let problem = if new().is_empty() {
        None
    } else if new().chars().count() < MIN_PASSWORD {
        Some(format!("Almeno {MIN_PASSWORD} caratteri."))
    } else if new() == current() {
        Some("La nuova password è uguale a quella attuale.".to_string())
    } else if !confirm().is_empty() && confirm() != new() {
        Some("Le due password non coincidono.".to_string())
    } else {
        None
    };
    let ready =
        !current().is_empty() && !new().is_empty() && confirm() == new() && problem.is_none();

    let submit = move |evt: FormEvent| {
        evt.prevent_default();
        if !ready {
            return;
        }
        busy.set(true);
        saved.set(false);
        spawn(async move {
            let client = store.client();
            if store
                .report(matrix::change_password(&client, &current(), &new()).await)
                .is_some()
            {
                current.set(String::new());
                new.set(String::new());
                confirm.set(String::new());
                saved.set(true);
            }
            busy.set(false);
        });
    };

    rsx! {
        form { class: "card", onsubmit: submit,
            div { class: "card-head",
                h3 { Icon { name: "key" } " Password" }
                p { class: "muted", "Cambiandola, le altre sessioni vengono disconnesse; questa resta attiva." }
            }
            div { class: "field",
                label { r#for: "pc", "Password attuale" }
                input { id: "pc", class: "input", r#type: "password", autocomplete: "current-password",
                    value: "{current}", oninput: move |e| { current.set(e.value()); saved.set(false); } }
            }
            div { class: "settings-pair",
                div { class: "field",
                    label { r#for: "pn", "Nuova password" }
                    input { id: "pn", class: "input", r#type: "password", autocomplete: "new-password",
                        value: "{new}", oninput: move |e| { new.set(e.value()); saved.set(false); } }
                }
                div { class: "field",
                    label { r#for: "pr", "Ripeti la nuova password" }
                    input { id: "pr", class: "input", r#type: "password", autocomplete: "new-password",
                        value: "{confirm}", oninput: move |e| { confirm.set(e.value()); saved.set(false); } }
                }
            }
            if let Some(p) = problem {
                span { class: "hint danger", "{p}" }
            } else {
                span { class: "hint", "Almeno {MIN_PASSWORD} caratteri." }
            }
            div { class: "card-foot",
                if saved() { Saved { text: "Password cambiata" } }
                button { r#type: "submit", class: "btn primary", disabled: busy() || !ready,
                    if busy() { Icon { name: "loader", class: "spin" } "Aggiornamento…" } else { "Cambia password" }
                }
            }
        }
    }
}

#[component]
fn SessionsCard() -> Element {
    let store = use_context::<Store>();
    let mut devices = use_resource(move || async move {
        let client = store.client.peek().clone();
        match client {
            Some(c) => matrix::devices(&c).await.map_err(|e| format!("{e:#}")),
            None => Ok(Vec::new()),
        }
    });
    // Sessione di cui si sta confermando la chiusura, e password per confermarla.
    let mut closing = use_signal(|| None::<String>);
    let mut password = use_signal(String::new);
    let mut busy = use_signal(|| false);

    let mut close = move |id: String| {
        busy.set(true);
        spawn(async move {
            let client = store.client();
            if store
                .report(matrix::delete_device(&client, &id, &password()).await)
                .is_some()
            {
                closing.set(None);
                password.set(String::new());
                devices.restart();
            }
            busy.set(false);
        });
    };

    let list = devices.read().clone();
    let others = matches!(&list, Some(Ok(l)) if l.len() > 1);

    rsx! {
        div { class: "list-card",
            div { class: "list-head",
                h3 { Icon { name: "monitor" } " Sessioni attive" }
                if let Some(Ok(l)) = &list { span { class: "pill", "{l.len()}" } }
            }
            match list {
                None => rsx! {
                    for i in 0..2 { div { key: "{i}", class: "skeleton-row", span { class: "skeleton circle" } span { class: "skeleton line" } } }
                },
                Some(Err(e)) => rsx! { div { class: "callout danger", span { class: "callout-icon", Icon { name: "alert" } } p { "{e}" } } },
                Some(Ok(list)) => rsx! {
                    for d in list {
                        div { key: "{d.device_id}", class: "list-item session",
                            span { class: "session-icon", Icon { name: "monitor" } }
                            div { class: "list-meta",
                                strong {
                                    {d.name.clone().unwrap_or_else(|| "Sessione senza nome".into())}
                                    if d.current { span { class: "pill success", "Questa sessione" } }
                                }
                                span { {session_detail(&d)} }
                            }
                            if !d.current {
                                if closing().as_deref() == Some(d.device_id.as_str()) {
                                    form { class: "confirm reveal",
                                        onsubmit: {
                                            let id = d.device_id.clone();
                                            move |e: FormEvent| { e.prevent_default(); close(id.clone()); }
                                        },
                                        input { class: "input sm", r#type: "password", placeholder: "La tua password",
                                            autocomplete: "current-password", value: "{password}", required: true,
                                            onmounted: move |e| async move { let _ = e.set_focus(true).await; },
                                            oninput: move |e| password.set(e.value()) }
                                        button { r#type: "button", class: "btn ghost sm",
                                            onclick: move |_| { closing.set(None); password.set(String::new()); },
                                            "Annulla"
                                        }
                                        button { r#type: "submit", class: "btn danger sm", disabled: busy() || password().is_empty(),
                                            if busy() { Icon { name: "loader", class: "spin" } } else { "Disconnetti" }
                                        }
                                    }
                                } else {
                                    button { class: "icon-btn ghost sm danger-hover", title: "Disconnetti questa sessione",
                                        onclick: {
                                            let id = d.device_id.clone();
                                            move |_| { closing.set(Some(id.clone())); password.set(String::new()); }
                                        },
                                        Icon { name: "logout" }
                                    }
                                }
                            }
                        }
                    }
                    if !others {
                        div { class: "room-list-empty pad", "Nessun'altra sessione aperta." }
                    }
                },
            }
        }
    }
}

/// «ID · ultimo accesso · IP» di una sessione.
fn session_detail(d: &matrix::DeviceInfo) -> String {
    let mut parts = vec![d.device_id.clone()];
    if let Some(ts) = d.last_seen_ts {
        parts.push(format!(
            "ultimo accesso {} {}",
            format_day(ts),
            format_ts(ts)
        ));
    }
    if let Some(ip) = &d.last_seen_ip {
        parts.push(ip.clone());
    }
    parts.join(" · ")
}

#[component]
fn LogoutCard() -> Element {
    let store = use_context::<Store>();
    rsx! {
        div { class: "card row-card",
            div { class: "card-head",
                h3 { Icon { name: "logout" } " Esci" }
                p { class: "muted", "Chiude la sessione su questo dispositivo. La cronologia resta sul server." }
            }
            button { class: "btn danger-outline", onclick: move |_| async move { store.logout().await },
                "Esci dall'account"
            }
        }
    }
}
