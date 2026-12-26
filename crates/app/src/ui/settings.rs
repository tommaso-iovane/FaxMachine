//! Impostazioni dell'utente: profilo, aspetto, password e sessioni attive.
use dioxus::{core::Task, prelude::*};
use serde::{Deserialize, Serialize};

use crate::{
    matrix,
    store::Store,
    ui::{
        CopyButton, format_day, format_ts,
        icons::{Avatar, Icon},
        short_name,
    },
};

/// Lunghezza minima della nuova password (come per gli account creati dagli admin).
const MIN_PASSWORD: usize = 10;

/// Sezioni della pagina, nell'ordine: (id dell'ancora, icona, etichetta nel menu).
const SECTIONS: [(&str, &str, &str); 9] = [
    ("set-profile", "user", "Profilo"),
    ("set-appearance", "palette", "Aspetto"),
    ("set-calls", "phone", "Chiamate"),
    ("set-shortcuts", "keyboard", "Scorciatoie"),
    ("set-notifications", "bell", "Notifiche e suoni"),
    ("set-password", "key", "Password"),
    ("set-sessions", "monitor", "Sessioni attive"),
    ("set-logout", "logout", "Esci"),
    ("set-version", "logo", "Versione"),
];

#[component]
pub fn SettingsPage() -> Element {
    let mut active = use_signal(|| SECTIONS[0].0.to_string());
    // Evidenzia nel menu la sezione in vista mentre si scorre la pagina. `go` scorre fino
    // a una sezione e per un attimo ignora lo scorrimento, così l'evidenziazione non salta
    // sulle sezioni attraversate (o su quella accanto, se l'ultima è troppo corta).
    use_future(move || async move {
        let mut ev = document::eval(
            r#"const page = document.querySelector(".page.settings");
if (page) {
  let last = "", lockUntil = 0;
  // Su schermi stretti il menu è una fila orizzontale: la voce attiva va tenuta in vista.
  const reveal = (id) => {
    const nav = page.querySelector(".settings-nav");
    const i = [...page.querySelectorAll(".settings-section")].findIndex((s) => s.id === id);
    const b = nav && i >= 0 ? nav.children[i] : null;
    if (b && nav.scrollWidth > nav.clientWidth) {
      nav.scrollTo({ left: b.offsetLeft - (nav.clientWidth - b.offsetWidth) / 2, behavior: "smooth" });
    }
  };
  const send = (id) => {
    if (!id || id === last) return;
    last = id;
    reveal(id);
    try { dioxus.send(id); } catch (_) {}
  };
  const spy = () => {
    if (Date.now() < lockUntil) return;
    const secs = [...page.querySelectorAll(".settings-section")];
    if (!secs.length) return;
    const top = page.getBoundingClientRect().top + 96;
    let cur = secs[0].id;
    for (const s of secs) if (s.getBoundingClientRect().top <= top) cur = s.id;
    if (page.scrollTop + page.clientHeight >= page.scrollHeight - 4) cur = secs[secs.length - 1].id;
    send(cur);
  };
  page.addEventListener("scroll", spy, { passive: true });
  window.__faxSettingsGo = (id) => {
    const el = document.getElementById(id);
    if (!el) return;
    lockUntil = Date.now() + 900;
    last = id;
    reveal(id);
    el.scrollIntoView({ behavior: "smooth", block: "start" });
  };
  spy();
}
await new Promise(() => {});"#,
        );
        while let Ok(id) = ev.recv::<String>().await {
            if *active.peek() != id {
                active.set(id);
            }
        }
    });
    let mut go = move |id: &'static str| {
        active.set(id.to_string());
        document::eval(&format!(
            "window.__faxSettingsGo && window.__faxSettingsGo({id:?})"
        ));
    };

    rsx! {
        div { class: "page settings scroll",
            div { class: "page-head",
                div {
                    h2 { "Impostazioni" }
                    p { class: "muted", "Il tuo profilo, l'aspetto dell'app e la sicurezza dell'account." }
                }
            }
            div { class: "settings-layout",
                nav { class: "settings-nav", aria_label: "Sezioni delle impostazioni",
                    for (id, icon, label) in SECTIONS {
                        button {
                            key: "{id}",
                            r#type: "button",
                            class: if active() == id { "settings-nav-item active" } else { "settings-nav-item" },
                            aria_current: if active() == id { "true" } else { "false" },
                            onclick: move |_| go(id),
                            Icon { name: icon }
                            span { "{label}" }
                        }
                    }
                }
                div { class: "settings-stack",
                    section { id: "set-profile", class: "settings-section", ProfileCard {} }
                    section { id: "set-appearance", class: "settings-section", AppearanceCard {} }
                    section { id: "set-calls", class: "settings-section", CallSettingsCard {} }
                    section { id: "set-shortcuts", class: "settings-section", ShortcutsCard {} }
                    section { id: "set-notifications", class: "settings-section", NotificationsCard {} }
                    section { id: "set-password", class: "settings-section", PasswordCard {} }
                    section { id: "set-sessions", class: "settings-section", SessionsCard {} }
                    section { id: "set-logout", class: "settings-section", LogoutCard {} }
                    section { id: "set-version", class: "settings-section", VersionCard {} }
                }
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

    // Descrizione (markdown), letta dal profilo pubblico.
    let mut bio = use_signal(String::new);
    let mut bio_saved = use_signal(String::new);
    let mut bio_preview = use_signal(|| false);
    let bio_me = me.clone();
    use_hook(move || {
        spawn(async move {
            if let Ok(p) = matrix::user_profile(&store.client(), &bio_me).await {
                let b = p.bio.unwrap_or_default();
                if bio.peek().is_empty() {
                    bio.set(b.clone());
                }
                bio_saved.set(b);
            }
        });
    });

    // Foto profilo: ritagliata a quadrato e ridotta nella webview, poi caricata su Matrix.
    let mut photo_busy = use_signal(|| false);
    let has_photo = store.avatar(&me).is_some();
    let me_photo = me.clone();
    let on_photo = move |evt: FormEvent| {
        let Some(file) = evt.files().into_iter().next() else {
            return;
        };
        let me = me_photo.clone();
        photo_busy.set(true);
        spawn(async move {
            match file.read_bytes().await {
                Ok(bytes) => match crate::thumb::square(&bytes, 256).await {
                    Some((mime, data)) => {
                        let url = matrix::data_url(&data);
                        let res = matrix::set_avatar(&store.client(), Some((mime, data))).await;
                        if store.report(res).is_some() {
                            store.avatars.write().insert(me, Some(url));
                        }
                    }
                    None => {
                        store.set_error("Immagine non valida: scegli un file JPEG, PNG o WebP.")
                    }
                },
                Err(e) => store.set_error(format!("Lettura dell'immagine: {e}")),
            }
            photo_busy.set(false);
        });
    };
    let me_rm = me.clone();
    let remove_photo = move |_| {
        let me = me_rm.clone();
        photo_busy.set(true);
        spawn(async move {
            if store
                .report(matrix::set_avatar(&store.client(), None).await)
                .is_some()
            {
                store.avatars.write().insert(me, None);
            }
            photo_busy.set(false);
        });
    };

    let name_changed = name().trim() != current.trim();
    let bio_changed = bio().trim() != bio_saved().trim();
    let bio_len = bio().trim().chars().count();
    let changed = (name_changed || bio_changed) && bio_len <= matrix::BIO_MAX;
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
            let mut ok = true;
            if name_changed {
                ok = store
                    .report(matrix::set_display_name(&client, &new).await)
                    .is_some();
                if ok {
                    store.display_name.set(Some(new).filter(|s| !s.is_empty()));
                    touched.set(false);
                }
            }
            if ok && bio_changed {
                let b = bio().trim().to_string();
                ok = store.report(matrix::set_bio(&client, &b).await).is_some();
                if ok {
                    bio_saved.set(b);
                }
            }
            saved.set(ok);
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
                label { class: "avatar-edit", title: "Cambia foto profilo", r#for: "avatar-file",
                    Avatar { seed: me.clone(), label: preview.clone(), size: "lg" }
                    span { class: "avatar-edit-overlay",
                        if photo_busy() { Icon { name: "loader", class: "spin" } } else { Icon { name: "camera" } }
                    }
                }
                div { class: "list-meta",
                    strong { "{preview}" }
                    span { class: "handle-row",
                        span { "{me}" }
                        CopyButton { text: me.clone(), label: "Copia il tuo ID" }
                    }
                    div { class: "row",
                        label { class: "link-btn", r#for: "avatar-file", "Cambia foto" }
                        if has_photo {
                            button { r#type: "button", class: "link-btn", disabled: photo_busy(), onclick: remove_photo, "Rimuovi" }
                        }
                    }
                    input { id: "avatar-file", r#type: "file", accept: "image/*", class: "sr-only", disabled: photo_busy(), onchange: on_photo }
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
                div { class: "field-head",
                    label { r#for: "sbio", "Su di me" }
                    div { class: "segmented sm",
                        button { r#type: "button", class: if !bio_preview() { "seg active" } else { "seg" },
                            onclick: move |_| bio_preview.set(false), "Scrivi" }
                        button { r#type: "button", class: if bio_preview() { "seg active" } else { "seg" },
                            onclick: move |_| bio_preview.set(true), "Anteprima" }
                    }
                }
                if bio_preview() {
                    div { class: "md bio-preview",
                        if bio().trim().is_empty() {
                            span { class: "muted", "Niente da mostrare." }
                        } else {
                            div { dangerous_inner_html: crate::markdown::render(bio().trim(), &[]) }
                        }
                    }
                } else {
                    textarea { id: "sbio", class: "input", rows: 4, value: "{bio}",
                        placeholder: "Qualcosa su di te: ruolo, interessi, come contattarti… (markdown)",
                        oninput: move |e| { bio.set(e.value()); saved.set(false); } }
                }
                span { class: if bio_len > matrix::BIO_MAX { "hint danger" } else { "hint" },
                    "Markdown supportato: **grassetto**, _corsivo_, [link](https://…), `codice`. {bio_len}/{matrix::BIO_MAX}"
                }
            }
            div { class: "field",
                label { r#for: "sm", "ID Matrix" }
                div { class: "input-with-btn",
                    input { id: "sm", class: "input", value: "{me}", readonly: true }
                    CopyButton { text: me.clone(), label: "Copia", show_label: true }
                }
                span { class: "hint", "Condividilo per farti trovare: serve per i messaggi diretti e gli inviti." }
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

/// Tavolozza offerta da `window.faxTheme.palettes()` (colori per la miniatura).
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
struct PaletteInfo {
    id: String,
    name: String,
    group: String,
    dark: bool,
    shell: String,
    surface: String,
    line: String,
    text: String,
    primary: String,
}

impl PaletteInfo {
    fn icon(&self) -> &'static str {
        if self.dark { "moon" } else { "sun" }
    }

    fn swatch(&self) -> String {
        swatch_style(
            &self.shell,
            &self.surface,
            &self.line,
            &self.text,
            &self.primary,
        )
    }
}

/// Colori scelti per la tavolozza personalizzata (il resto lo deriva `theme.js`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct CustomColors {
    bg: String,
    text: String,
    primary: String,
}

impl Default for CustomColors {
    fn default() -> Self {
        CustomColors {
            bg: "#1e1e2e".into(),
            text: "#cdd6f4".into(),
            primary: "#cba6f7".into(),
        }
    }
}

/// Stato del tema letto da `window.faxTheme` all'apertura della pagina.
#[derive(Default, Deserialize)]
#[serde(default)]
struct ThemeState {
    mode: String,
    palette: String,
    palettes: Vec<PaletteInfo>,
    custom: Option<CustomColors>,
}

/// Stile inline della miniatura: le variabili lette da `.theme-swatch.pal`.
fn swatch_style(shell: &str, surface: &str, line: &str, text: &str, primary: &str) -> String {
    format!(
        "--sw-shell:{shell};--sw-surface:{surface};--sw-line:{line};--sw-text:{text};--sw-accent:{primary}"
    )
}

#[component]
fn AppearanceCard() -> Element {
    let store = use_context::<Store>();
    let mut mode = use_signal(|| ThemeMode::System);
    let mut palette = use_signal(|| "default".to_string());
    let mut palettes = use_signal(Vec::<PaletteInfo>::new);
    let mut custom = use_signal(CustomColors::default);
    use_hook(move || {
        spawn(async move {
            let js = "const t = window.faxTheme; return t ? { mode: t.mode(), palette: t.palette(), \
                      palettes: t.palettes(), custom: t.custom() } : {}";
            let Ok(v) = document::eval(js).await else {
                return;
            };
            let st: ThemeState = serde_json::from_value(v).unwrap_or_default();
            mode.set(match st.mode.as_str() {
                "light" => ThemeMode::Light,
                "dark" => ThemeMode::Dark,
                _ => ThemeMode::System,
            });
            if !st.palette.is_empty() {
                palette.set(st.palette);
            }
            palettes.set(st.palettes);
            if let Some(c) = st.custom {
                custom.set(c);
            }
        });
    });

    // Esegue `js` (che restituisce se il tema ora è scuro) e aggiorna `Store::dark`.
    let run = move |js: String| {
        let mut dark = store.dark;
        spawn(async move {
            if let Ok(v) = document::eval(&js).await {
                dark.set(v.as_bool().unwrap_or(false));
            }
        });
    };

    let mut pick_mode = move |m: ThemeMode| {
        mode.set(m);
        palette.set("default".into());
        run(format!("return window.faxTheme.set('{}')", m.js()));
    };
    let mut pick_palette = move |id: String| {
        // Gli id vengono da `theme.js`; serde_json li rende comunque una stringa JS valida.
        let js = format!(
            "return window.faxTheme.setPalette({})",
            serde_json::to_string(&id).unwrap_or_default()
        );
        palette.set(id);
        run(js);
    };
    let mut set_color = move |field: &'static str, value: String| {
        let mut c = custom();
        match field {
            "bg" => c.bg = value,
            "text" => c.text = value,
            _ => c.primary = value,
        }
        let js = format!(
            "return window.faxTheme.setCustom({})",
            serde_json::to_string(&c).unwrap_or_default()
        );
        custom.set(c);
        palette.set("custom".into());
        run(js);
    };

    let options = [
        (ThemeMode::Light, "sun", "Chiaro"),
        (ThemeMode::Dark, "moon", "Scuro"),
        (ThemeMode::System, "monitor", "Sistema"),
    ];
    let is_default = palette() == "default";

    // Tavolozze raggruppate, nell'ordine in cui le elenca `theme.js`.
    let mut groups: Vec<(String, Vec<PaletteInfo>)> = Vec::new();
    for p in palettes() {
        match groups.iter_mut().find(|(g, _)| *g == p.group) {
            Some((_, list)) => list.push(p),
            None => groups.push((p.group.clone(), vec![p])),
        }
    }
    let c = custom();
    let custom_style = swatch_style(&c.bg, &c.bg, &c.text, &c.text, &c.primary);
    let color_fields = [
        ("bg", "Sfondo", c.bg.clone()),
        ("text", "Testo", c.text.clone()),
        ("primary", "Colore principale", c.primary.clone()),
    ];

    rsx! {
        div { class: "card",
            div { class: "card-head",
                h3 { Icon { name: "palette" } " Aspetto" }
                p { class: "muted", "Il tema vale solo su questo dispositivo." }
            }
            div { class: "palette-group",
                h4 { class: "settings-sub", "Fax Machine" }
                div { class: "theme-picker", role: "radiogroup",
                    for (m, icon, label) in options {
                        button { key: "{label}", r#type: "button", role: "radio",
                            class: if is_default && mode() == m { "theme-option active" } else { "theme-option" },
                            "aria-checked": is_default && mode() == m,
                            onclick: move |_| pick_mode(m),
                            span { class: "theme-swatch {m.js()}" }
                            span { class: "theme-label", Icon { name: icon } "{label}" }
                        }
                    }
                }
            }
            for (group, list) in groups {
                div { key: "{group}", class: "palette-group",
                    h4 { class: "settings-sub", "{group}" }
                    div { class: "palette-picker", role: "radiogroup",
                        for p in list {
                            button { key: "{p.id}", r#type: "button", role: "radio",
                                class: if palette() == p.id { "theme-option active" } else { "theme-option" },
                                "aria-checked": palette() == p.id,
                                onclick: {
                                    let id = p.id.clone();
                                    move |_| pick_palette(id.clone())
                                },
                                span { class: "theme-swatch pal",
                                    style: p.swatch(),
                                }
                                span { class: "theme-label",
                                    Icon { name: p.icon() }
                                    "{p.name}"
                                }
                            }
                        }
                    }
                }
            }
            div { class: "palette-group",
                h4 { class: "settings-sub", "Personalizzato" }
                div { class: "palette-picker", role: "radiogroup",
                    button { r#type: "button", role: "radio",
                        class: if palette() == "custom" { "theme-option active" } else { "theme-option" },
                        "aria-checked": palette() == "custom",
                        onclick: move |_| pick_palette("custom".into()),
                        span { class: "theme-swatch pal", style: custom_style }
                        span { class: "theme-label", Icon { name: "palette" } "I tuoi colori" }
                    }
                }
                if palette() == "custom" {
                    div { class: "palette-custom",
                        for (field, caption, value) in color_fields {
                            label { key: "{field}", class: "color-field",
                                input { r#type: "color", value: "{value}",
                                    oninput: move |e| set_color(field, e.value()),
                                }
                                span { "{caption}" br {} code { "{value}" } }
                            }
                        }
                    }
                    p { class: "muted small",
                        "Bordi, superfici e colori secondari si ricavano da questi tre. "
                        "Lo sfondo decide se il tema è chiaro o scuro."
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
    /// Rimozione del rumore di fondo con una rete neurale (`assets/noise.js`): `off`,
    /// `rnnoise` o `gtcrn`.
    noise_filter: String,
    volume: u32,
    join_mic: bool,
    join_cam: bool,
    /// `motion` (fluida) o `detail` (testo nitido).
    screen_mode: String,
    /// Effetto della webcam: `none`, `blur` o `image`.
    bg_effect: String,
    /// Immagine di sfondo (data URL JPEG già ridotto).
    bg_image: String,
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

/// Scorciatoie da tastiera della chiamata, modificabili (salvate per dispositivo).
#[component]
fn ShortcutsCard() -> Element {
    use crate::shortcuts::{self, Action, SHORTCUTS, Shortcuts};
    let keys = SHORTCUTS.read().clone();
    // Azione di cui si sta registrando la nuova combinazione.
    let mut recording = use_signal(|| None::<Action>);
    let mut error = use_signal(|| None::<String>);
    use_drop(move || {
        if recording.peek().is_some() {
            shortcuts::cancel_record();
        }
    });

    let mut start = move |a: Action| {
        if recording.peek().is_some() {
            shortcuts::cancel_record();
        }
        recording.set(Some(a));
        error.set(None);
        spawn(async move {
            let res = shortcuts::record().await;
            // Un'altra registrazione ha preso il posto di questa.
            if *recording.peek() != Some(a) {
                return;
            }
            recording.set(None);
            match res {
                Ok(Some(c)) => {
                    let mut s = SHORTCUTS.peek().clone();
                    if let Some(other) = s.conflict(a, &c) {
                        error.set(Some(format!(
                            "{} è già usata per «{}».",
                            c.label(),
                            other.label()
                        )));
                        return;
                    }
                    s.set(a, Some(c));
                    shortcuts::save(s);
                }
                Ok(None) => {}
                Err(e) => error.set(Some(e)),
            }
        });
    };

    rsx! {
        div { class: "card",
            div { class: "card-head",
                h3 { Icon { name: "keyboard" } " Scorciatoie da tastiera" }
                p { class: "muted", "Valgono in tutta l'app mentre sei in chiamata. Su macOS puoi usare ⌘ al posto di Ctrl. Le modifiche restano su questo dispositivo." }
            }
            div { class: "shortcut-list",
                for a in Action::ALL {
                    div { key: "{a.id()}", class: "shortcut-row",
                        span { "{a.label()}" }
                        span { class: "shortcut-edit",
                            if *recording.read() == Some(a) {
                                span { class: "muted small", "Premi la combinazione… (Esc per annullare)" }
                            } else if let Some(c) = keys.get(a) {
                                span { class: "keys",
                                    for k in c.keys() {
                                        kbd { key: "{k}", "{k}" }
                                    }
                                }
                            } else {
                                span { class: "muted small", "Disattivata" }
                            }
                            button { r#type: "button", class: "btn ghost sm",
                                onclick: move |_| start(a),
                                "Modifica"
                            }
                            if keys.get(a).is_some() {
                                button { r#type: "button", class: "btn ghost sm", title: "Disattiva la scorciatoia",
                                    onclick: move |_| {
                                        let mut s = SHORTCUTS.peek().clone();
                                        s.set(a, None);
                                        shortcuts::save(s);
                                    },
                                    Icon { name: "x" }
                                }
                            }
                        }
                    }
                }
            }
            if let Some(e) = error() {
                p { class: "error small", role: "alert", "{e}" }
            }
            if keys != Shortcuts::default() {
                div {
                    button { r#type: "button", class: "btn sm",
                        onclick: move |_| {
                            error.set(None);
                            shortcuts::save(Shortcuts::default());
                        },
                        "Ripristina predefinite"
                    }
                }
            }
        }
    }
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
                store.set_error(format!("Impostazioni chiamate: {e}"));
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

            h4 { class: "settings-sub", "Rimozione del rumore di fondo" }
            if NATIVE_FX {
                span { class: "hint",
                    "Non disponibile nell'app desktop per Linux: lì resta la riduzione del rumore qui sopra."
                }
            } else {
                div { class: "theme-picker", role: "radiogroup",
                    for (kind, label, text) in [
                        ("off", "Spenta", "Solo la riduzione del rumore qui sopra."),
                        ("rnnoise", "Leggera", "RNNoise: toglie ventole, tastiera e brusio. Pesa pochissimo."),
                        ("gtcrn", "Avanzata", "GTCRN: voce più pulita anche con rumori forti. Usa più CPU."),
                    ] {
                        button { key: "{kind}", r#type: "button", role: "radio",
                            class: if p.noise_filter == kind || (p.noise_filter.is_empty() && kind == "rnnoise") { "theme-option active" } else { "theme-option" },
                            "aria-checked": p.noise_filter == kind,
                            onclick: move |_| update(Box::new(move |p| p.noise_filter = kind.to_string())),
                            span { class: "theme-label", Icon { name: "mic" } "{label}" }
                            span { class: "muted small", "{text}" }
                        }
                    }
                }
                span { class: "hint", "Gira sul tuo dispositivo e si applica subito, anche durante una chiamata. La prova del microfono mostra il livello già filtrato." }
            }

            WebcamEffects {
                effect: p.bg_effect.clone(),
                image: p.bg_image.clone(),
                device: p.video_input.clone(),
                onchange: move |(effect, image): (String, String)| {
                    update(Box::new(move |p| {
                        p.bg_effect = effect;
                        p.bg_image = image;
                    }))
                },
            }

            h4 { class: "settings-sub", "Condivisione schermo" }
            div { class: "theme-picker", role: "radiogroup",
                for (mode, icon, label, text) in [
                    ("motion", "video", "Fluida", "30 fps: video, demo, scorrimento."),
                    ("detail", "file", "Testo nitido", "15 fps, risoluzione piena: codice e documenti."),
                ] {
                    button { key: "{mode}", r#type: "button", role: "radio",
                        class: if p.screen_mode == mode || (p.screen_mode.is_empty() && mode == "motion") { "theme-option active" } else { "theme-option" },
                        "aria-checked": p.screen_mode == mode,
                        onclick: move |_| update(Box::new(move |p| p.screen_mode = mode.to_string())),
                        span { class: "theme-label", Icon { name: icon } "{label}" }
                        span { class: "muted small", "{text}" }
                    }
                }
            }
            span { class: "hint", "Vale dalla prossima condivisione." }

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

/// Preferenze dei suoni, salvate da `sounds.js` (localStorage) su questo dispositivo.
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
struct SoundPrefs {
    calls: bool,
    /// Suoni delle azioni in chiamata (microfono, chi entra e chi esce…).
    cues: bool,
    /// `all`, `direct` (messaggi diretti e menzioni) o `none`.
    messages: String,
    system: bool,
}

#[component]
fn NotificationsCard() -> Element {
    let store = use_context::<Store>();
    let mut prefs = use_signal(|| None::<SoundPrefs>);
    let mut system_ok = use_signal(|| false);
    use_hook(move || {
        spawn(async move {
            if let Ok(v) =
                crate::ui::call::js("return window.faxSound ? window.faxSound.prefs() : null").await
                && let Ok(p) = serde_json::from_value::<SoundPrefs>(v)
            {
                prefs.set(Some(p));
            }
            if let Ok(v) = crate::ui::call::js(
                "return !!(window.faxSound && window.faxSound.supportsSystem())",
            )
            .await
            {
                system_ok.set(v.as_bool().unwrap_or(false));
            }
        });
    });
    use_drop(|| {
        document::eval("window.faxSound && window.faxSound.stopRing()");
    });

    let update = move |f: Box<dyn FnOnce(&mut SoundPrefs)>| {
        let Some(mut p) = prefs() else { return };
        f(&mut p);
        spawn(async move {
            let json = serde_json::to_string(&p).unwrap_or_default();
            // `setPrefs` può spegnere le notifiche di sistema se il permesso è negato.
            match crate::ui::call::js(&format!("return await window.faxSound.setPrefs({json})"))
                .await
            {
                Ok(v) => {
                    if let Ok(saved) = serde_json::from_value::<SoundPrefs>(v) {
                        if p.system && !saved.system {
                            store.set_error("Le notifiche di sistema non sono state permesse.");
                        }
                        prefs.set(Some(saved));
                    }
                }
                Err(e) => store.set_error(format!("Preferenze non salvate: {e}")),
            }
        });
    };

    let Some(p) = prefs() else {
        return rsx! {};
    };
    let options = [
        ("all", "Tutti i messaggi"),
        ("direct", "Messaggi diretti e menzioni"),
        ("none", "Nessuno"),
    ];

    rsx! {
        div { class: "card",
            div { class: "card-head",
                h3 { Icon { name: "bell" } " Notifiche e suoni" }
                p { class: "muted", "Avvisi mentre l'app è aperta, salvati su questo dispositivo." }
            }
            div { class: "switch-list",
                SwitchRow { title: "Suoneria delle chiamate",
                    text: "Squilla quando qualcuno ti chiama in un messaggio diretto o avvia una chiamata in una stanza.",
                    checked: p.calls,
                    onchange: move |v: bool| update(Box::new(move |p| p.calls = v)) }
                SwitchRow { title: "Suoni durante la chiamata",
                    text: "Un suono breve quando accendi o spegni microfono e audio, quando qualcuno entra, esce, condivide lo schermo o alza la mano.",
                    checked: p.cues,
                    onchange: move |v: bool| update(Box::new(move |p| p.cues = v)) }
                if system_ok() {
                    SwitchRow { title: "Notifiche di sistema",
                        text: "Mostra un avviso del sistema operativo quando l'app non è in primo piano.",
                        checked: p.system,
                        onchange: move |v: bool| update(Box::new(move |p| p.system = v)) }
                }
            }
            div { class: "field",
                label { r#for: "ns-msg", "Suono dei messaggi" }
                select { id: "ns-msg", class: "input",
                    onchange: move |e| {
                        let v = e.value();
                        update(Box::new(move |p| p.messages = v));
                    },
                    for (value, label) in options {
                        option { key: "{value}", value: value, selected: p.messages == value, "{label}" }
                    }
                }
                span { class: "hint", "Non suona per la stanza che hai aperta, se la finestra è in primo piano." }
            }
            div { class: "row",
                button { class: "btn sm",
                    onclick: move |_| async move {
                        let _ = crate::ui::call::js(
                            "window.faxSound.ring(); setTimeout(() => window.faxSound.stopRing(), 5000); return true;",
                        ).await;
                    },
                    Icon { name: "phone" } "Prova suoneria"
                }
                button { class: "btn sm",
                    onclick: move |_| async move {
                        let _ = crate::ui::call::js("return window.faxSound.chime()").await;
                    },
                    Icon { name: "bell" } "Prova avviso"
                }
            }
        }
    }
}

/// Desktop Linux: la camera la cattura il motore nativo (`rtc`), che applica anche gli
/// effetti; altrove li applica `assets/effects.js` nella pagina.
pub(crate) const NATIVE_FX: bool = cfg!(all(feature = "desktop", target_os = "linux"));

fn fx_preview_stop() {
    #[cfg(all(feature = "desktop", target_os = "linux"))]
    crate::rtc::preview_off();
    #[cfg(not(all(feature = "desktop", target_os = "linux")))]
    document::eval("window.__faxFxStop && (window.__faxFxStop(), window.__faxFxStop = null)");
}

/// Legge un'immagine scelta dall'utente e la riduce (`faxEffects.shrinkImage`) a un data
/// URL JPEG da usare come sfondo della webcam.
pub(crate) async fn background_image(f: dioxus::html::FileData) -> Result<String, String> {
    use base64::Engine;
    let mime = f.content_type().unwrap_or_else(|| "image/jpeg".into());
    let bytes = f.read_bytes().await.map_err(|e| e.to_string())?;
    let src = format!(
        "data:{mime};base64,{}",
        base64::engine::general_purpose::STANDARD.encode(&bytes)
    );
    let code = format!(
        "return await window.faxEffects.shrinkImage({})",
        serde_json::to_string(&src).unwrap_or_default()
    );
    let v = crate::ui::call::js(&code).await?;
    Ok(v.as_str().unwrap_or_default().to_string())
}

/// Effetti della webcam (sfondo sfocato o immagine) con anteprima dal vivo.
#[component]
fn WebcamEffects(
    effect: String,
    image: String,
    device: String,
    onchange: EventHandler<(String, String)>,
) -> Element {
    let store = use_context::<Store>();
    let mut previewing = use_signal(|| false);
    let mut busy = use_signal(|| false);
    let mut supported = use_signal(|| true);
    // Desktop Linux: URL del flusso MJPEG dell'anteprima nativa.
    let mut native_url = use_signal(|| None::<String>);
    use_hook(move || {
        if NATIVE_FX {
            return;
        }
        spawn(async move {
            if let Ok(v) =
                crate::ui::call::js("return !!(window.faxEffects && window.faxEffects.supported())")
                    .await
            {
                supported.set(v.as_bool().unwrap_or(false));
            }
        });
    });
    use_drop(fx_preview_stop);

    // (Ri)avvia l'anteprima con l'effetto indicato.
    let start = move |effect: String, image: String, device: String| {
        spawn(async move {
            busy.set(true);
            #[cfg(all(feature = "desktop", target_os = "linux"))]
            {
                crate::rtc::set_effect(&effect, &image);
                match crate::rtc::preview(Some(device)).await {
                    Ok(url) => {
                        native_url.set(url);
                        previewing.set(true);
                    }
                    Err(e) => {
                        previewing.set(false);
                        store.set_error(format!("Anteprima della webcam non riuscita: {e}"));
                    }
                }
                busy.set(false);
                return;
            }
            #[allow(unreachable_code)]
            let code = format!(
                "if (window.__faxFxStop) {{ window.__faxFxStop(); window.__faxFxStop = null; }}\
                 const v = document.getElementById('fx-preview');\
                 if (!v) return false;\
                 window.__faxFxStop = await window.faxEffects.preview(v, {}, {}, {});\
                 return true;",
                serde_json::to_string(&effect).unwrap_or_default(),
                serde_json::to_string(&image).unwrap_or_default(),
                serde_json::to_string(&device).unwrap_or_default(),
            );
            match crate::ui::call::js(&code).await {
                Ok(_) => previewing.set(true),
                Err(e) => {
                    previewing.set(false);
                    store.set_error(format!("Anteprima della webcam non riuscita: {e}"));
                }
            }
            busy.set(false);
        });
    };
    let mut stop = move || {
        fx_preview_stop();
        native_url.set(None);
        previewing.set(false);
    };

    if !supported() {
        return rsx! {
            h4 { class: "settings-sub", "Effetti della webcam" }
            span { class: "hint", "Questo ambiente non permette di elaborare il video della webcam." }
        };
    }

    let current = if effect.is_empty() {
        "none".to_string()
    } else {
        effect.clone()
    };
    let options = [
        ("none", "video", "Nessuno"),
        ("blur", "sparkles", "Sfondo sfocato"),
        ("image", "image", "Immagine"),
    ];
    let (img_for_pick, dev_for_pick) = (image.clone(), device.clone());
    let dev_for_upload = device.clone();

    rsx! {
        h4 { class: "settings-sub", "Effetti della webcam" }
        div { class: "theme-picker", role: "radiogroup",
            for (value, icon, label) in options {
                button { key: "{value}", r#type: "button", role: "radio",
                    class: if current == value { "theme-option active" } else { "theme-option" },
                    "aria-checked": current == value,
                    onclick: {
                        let (img, dev) = (img_for_pick.clone(), dev_for_pick.clone());
                        move |_| {
                            onchange.call((value.to_string(), img.clone()));
                            if previewing() { start(value.to_string(), img.clone(), dev.clone()); }
                        }
                    },
                    span { class: "theme-label", Icon { name: icon } "{label}" }
                }
            }
        }
        if current == "image" {
            div { class: "fx-image-row",
                if !image.is_empty() {
                    img { class: "fx-image-thumb", src: "{image}", alt: "Sfondo scelto" }
                }
                label { class: "btn sm",
                    Icon { name: "upload" }
                    if image.is_empty() { "Scegli un'immagine" } else { "Cambia immagine" }
                    input { r#type: "file", accept: "image/*", class: "sr-only",
                        onchange: move |e: FormEvent| {
                            let files = e.files();
                            let dev = dev_for_upload.clone();
                            spawn(async move {
                                let Some(f) = files.into_iter().next() else { return };
                                match background_image(f).await {
                                    Ok(small) => {
                                        onchange.call(("image".into(), small.clone()));
                                        if previewing() { start("image".into(), small, dev); }
                                    }
                                    Err(e) => store.set_error(format!("Immagine non valida: {e}")),
                                }
                            });
                        }
                    }
                }
            }
        }
        div { class: "fx-preview-wrap",
            if NATIVE_FX {
                if let Some(url) = native_url() {
                    img { class: "fx-preview on", src: "{url}", alt: "Anteprima della webcam" }
                }
            } else {
                video { id: "fx-preview", class: if previewing() { "fx-preview on" } else { "fx-preview" },
                    autoplay: true, muted: true, playsinline: true }
            }
            if !previewing() {
                span { class: "fx-preview-empty muted small", "Anteprima spenta" }
            }
        }
        div { class: "row",
            if previewing() {
                button { class: "btn sm", onclick: move |_| stop(), Icon { name: "video-off" } "Ferma anteprima" }
            } else {
                button { class: "btn sm", disabled: busy(),
                    onclick: {
                        let (eff, img, dev) = (current.clone(), image.clone(), device.clone());
                        move |_| start(eff.clone(), img.clone(), dev.clone())
                    },
                    if busy() { Icon { name: "loader", class: "spin" } } else { Icon { name: "video" } }
                    "Anteprima"
                }
            }
            if !NATIVE_FX {
                span { class: "hint", "Il primo avvio scarica il modello (circa 9 MB)." }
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
    let mut busy = use_signal(|| false);
    let mut security = use_resource(move || async move {
        let client = store.client.peek().clone()?;
        matrix::security_status(&client).await.ok()
    });
    // A verifica conclusa si aggiornano stato e badge delle sessioni.
    let finished = store
        .verification
        .read()
        .as_ref()
        .is_some_and(|f| f.phase == crate::verify::Phase::Done);
    use_effect(use_reactive!(|finished| {
        if finished {
            devices.restart();
            security.restart();
        }
    }));
    let verify = move |id: String| {
        spawn(async move {
            store.report(crate::verify::start(store, id).await);
        });
    };
    // Attivazione della firma incrociata (chiede la password).
    let mut enabling = use_signal(|| false);
    let mut cs_password = use_signal(String::new);
    let mut enable = move |_: ()| {
        busy.set(true);
        spawn(async move {
            let client = store.client();
            if store
                .report(matrix::enable_cross_signing(&client, &cs_password()).await)
                .is_some()
            {
                enabling.set(false);
                cs_password.set(String::new());
                security.restart();
                devices.restart();
            }
            busy.set(false);
        });
    };
    // Sessione di cui si sta confermando la chiusura, e password per confermarla.
    let mut closing = use_signal(|| None::<String>);
    let mut password = use_signal(String::new);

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
            match security.read().clone().flatten() {
                Some(sec) if !sec.cross_signing => rsx! {
                    div { class: "callout",
                        span { class: "callout-icon", Icon { name: "shield" } }
                        div { class: "callout-body",
                            strong { "Attiva la verifica delle sessioni" }
                            span { "Crea le chiavi di firma dell'account: le sessioni verificate tra loro si scambiano i messaggi cifrati in sicurezza." }
                        }
                        if enabling() {
                            form { class: "confirm reveal",
                                onsubmit: move |e: FormEvent| { e.prevent_default(); enable(()); },
                                input { class: "input sm", r#type: "password", placeholder: "La tua password",
                                    autocomplete: "current-password", value: "{cs_password}", required: true,
                                    oninput: move |e| cs_password.set(e.value()) }
                                button { r#type: "submit", class: "btn primary sm", disabled: busy() || cs_password().is_empty(),
                                    if busy() { Icon { name: "loader", class: "spin" } } else { "Attiva" }
                                }
                            }
                        } else {
                            button { class: "btn primary sm", onclick: move |_| enabling.set(true), "Attiva" }
                        }
                    }
                },
                Some(sec) if !sec.this_verified => rsx! {
                    div { class: "callout danger",
                        span { class: "callout-icon", Icon { name: "shield" } }
                        div { class: "callout-body",
                            strong { "Questa sessione non è verificata" }
                            span { "Verificala da un'altra tua sessione già verificata: «Verifica» accanto a questa, oppure da qui verso l'altra." }
                        }
                    }
                },
                _ => rsx! {},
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
                                    if d.current { span { class: "pill primary", "Questa sessione" } }
                                    match d.verified {
                                        Some(true) => rsx! { span { class: "pill success", title: "Le chiavi di questa sessione sono verificate", Icon { name: "check" } "Verificata" } },
                                        Some(false) => rsx! { span { class: "pill danger", "Non verificata" } },
                                        None => rsx! {},
                                    }
                                }
                                span { {session_detail(&d)} }
                            }
                            if !d.current && d.verified == Some(false) && closing().as_deref() != Some(d.device_id.as_str()) {
                                button { class: "btn sm", title: "Verifica con il confronto delle emoji",
                                    onclick: {
                                        let id = d.device_id.clone();
                                        move |_| verify(id.clone())
                                    },
                                    Icon { name: "shield" } "Verifica"
                                }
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

/// Versione in uso e, dove l'app si aggiorna da sola, il controllo manuale.
#[component]
fn VersionCard() -> Element {
    const VERSION: &str = env!("CARGO_PKG_VERSION");
    rsx! {
        div { class: "card row-card",
            div { class: "card-head",
                h3 { Icon { name: "logo" } " Versione" }
                p { class: "muted", "Fax Machine {VERSION}" }
                {update_line()}
            }
            {update_button()}
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn update_line() -> Element {
    rsx! { p { class: "hint", "Sul web si usa sempre l'ultima versione pubblicata." } }
}

#[cfg(target_arch = "wasm32")]
fn update_button() -> Element {
    rsx! {}
}

#[cfg(not(target_arch = "wasm32"))]
fn update_line() -> Element {
    use crate::update::{CHECK, Check, STATUS, Status};
    if !crate::update::enabled() {
        return rsx! { p { class: "hint", "Aggiornamenti automatici spenti in questa build." } };
    }
    let (text, danger) = match (&*CHECK.read(), &*STATUS.read()) {
        (Check::Running, _) => ("Controllo in corso…".to_string(), false),
        (_, Status::Installing { version }) => {
            (format!("Aggiornamento a {version} in corso…"), false)
        }
        (_, Status::Installed { version }) => (
            format!("Versione {version} installata: riavvia l'app per usarla."),
            false,
        ),
        (_, Status::Available { version }) => {
            (format!("Versione {version} pronta da installare."), false)
        }
        (_, Status::Failed { version, error }) => (
            format!("Aggiornamento a {version} non riuscito: {error}"),
            true,
        ),
        (Check::Never, _) => (
            "Gli aggiornamenti si controllano da soli ogni 6 ore.".to_string(),
            false,
        ),
        (Check::UpToDate, _) => ("È la versione più recente.".to_string(), false),
        (Check::Found, _) => ("Nuova versione trovata.".to_string(), false),
        (Check::Error(e), _) => (format!("Controllo non riuscito: {e}"), true),
    };
    rsx! { p { class: if danger { "hint danger" } else { "hint" }, "{text}" } }
}

#[cfg(not(target_arch = "wasm32"))]
fn update_button() -> Element {
    use crate::update::{CHECK, Check};
    if !crate::update::enabled() {
        return rsx! {};
    }
    let running = *CHECK.read() == Check::Running;
    rsx! {
        button { class: "btn", disabled: running,
            onclick: move |_| { spawn(crate::update::check_now()); },
            if running { "Controllo…" } else { "Controlla aggiornamenti" }
        }
    }
}
