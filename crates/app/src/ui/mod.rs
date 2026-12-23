pub mod admin;
pub mod board;
pub mod call;
pub mod chat;
pub mod commands;
pub mod emoji;
pub mod files;
pub mod gifs;
pub mod icons;
pub mod invite;
pub mod login;
pub mod members;
pub mod room;
pub mod search;
pub mod settings;
pub mod shell;
pub mod soundboard;
#[cfg(feature = "desktop")]
pub mod titlebar;
pub mod user;
pub mod verify;

use dioxus::prelude::*;

use crate::{store::Store, ui::icons::Icon};

/// Messaggio d'errore globale, chiudibile.
#[component]
pub fn Toast() -> Element {
    let mut store = use_context::<Store>();
    let err = store.error.read().clone();
    rsx! {
        if let Some(msg) = err {
            div { class: "toast", role: "alert", onclick: move |_| store.error.set(None),
                span { class: "toast-icon", Icon { name: "alert" } }
                div { class: "toast-body",
                    strong { "Qualcosa è andato storto" }
                    span { "{msg}" }
                }
                button { class: "icon-btn ghost sm", title: "Chiudi", Icon { name: "x" } }
            }
        }
    }
}

/// Permessi dell'utente corrente nella stanza. Finché non si conoscono valgono quelli di un
/// membro senza diritto d'invito.
pub fn use_rights(room_id: String) -> crate::matrix::Rights {
    let store = use_context::<Store>();
    let rights = use_resource(use_reactive!(|room_id| async move {
        let client = store.client.peek().clone()?;
        let room = crate::matrix::room(&client, &room_id).ok()?;
        Some(crate::matrix::my_rights(&room).await)
    }));
    let r = *rights.read();
    r.flatten().unwrap_or_default()
}

/// Copia `text` negli appunti. `navigator.clipboard` manca fuori dai contesti sicuri
/// (e in alcune webview): in quel caso si passa da una textarea e `execCommand`.
pub async fn copy_text(text: &str) -> bool {
    let t = serde_json::to_string(text).unwrap_or_default();
    let code = format!(
        r#"const t = {t};
try {{ await navigator.clipboard.writeText(t); return true; }} catch (_) {{}}
const ta = document.createElement("textarea");
ta.value = t; ta.setAttribute("readonly", ""); ta.style.position = "fixed"; ta.style.opacity = "0";
document.body.appendChild(ta); ta.select();
let ok = false;
try {{ ok = document.execCommand("copy"); }} catch (_) {{}}
ta.remove();
return ok;"#
    );
    document::eval(&code)
        .await
        .ok()
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

/// Pulsante «copia»: copia `text` e mostra «Copiato» per un paio di secondi.
#[component]
pub fn CopyButton(
    text: String,
    #[props(default = "Copia".to_string())] label: String,
    /// Mostra anche l'etichetta accanto all'icona.
    #[props(default)]
    show_label: bool,
) -> Element {
    let store = use_context::<Store>();
    let mut done = use_signal(|| false);
    let title = label.clone();
    let icon = if done() { "check" } else { "copy" };
    let text_label = if done() {
        "Copiato".to_string()
    } else {
        label.clone()
    };
    rsx! {
        button { r#type: "button", class: if done() { "copy-btn btn ghost sm done" } else { "copy-btn btn ghost sm" },
            title: "{title}", aria_label: "{title}",
            onclick: move |_| {
                let text = text.clone();
                spawn(async move {
                    if copy_text(&text).await {
                        done.set(true);
                        crate::ui::call::sleep_ms(1800).await;
                        done.set(false);
                    } else {
                        store.set_error("Impossibile copiare negli appunti.");
                    }
                });
            },
            Icon { name: icon }
            if show_label { span { "{text_label}" } }
        }
    }
}

/// Stato vuoto con icona, titolo e testo, con eventuale azione come figlio.
#[component]
pub fn EmptyState(
    icon: &'static str,
    title: String,
    #[props(default)] text: String,
    #[props(default)] children: Element,
) -> Element {
    rsx! {
        div { class: "empty-state",
            span { class: "empty-icon", Icon { name: icon } }
            h3 { "{title}" }
            if !text.is_empty() { p { "{text}" } }
            {children}
        }
    }
}

/// Nome breve da un MXID (`@mario:example.org` → `mario`).
pub fn short_name(user_id: &str) -> String {
    user_id
        .trim_start_matches('@')
        .split(':')
        .next()
        .unwrap_or(user_id)
        .to_string()
}

/// Millisecondi correnti dall'epoca Unix.
fn now_ms() -> u64 {
    #[cfg(target_arch = "wasm32")]
    {
        js_sys::Date::now() as u64
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0)
    }
}

/// Timestamp spostato sul fuso orario locale, con l'ora legale in vigore in quel momento.
fn local_ms(ts: u64) -> i64 {
    #[cfg(target_arch = "wasm32")]
    {
        let date = js_sys::Date::new(&js_sys::Number::from(ts as f64).into());
        ts as i64 - (date.get_timezone_offset() * 60_000.0) as i64
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        use chrono::{Local, Offset, TimeZone};
        let offset_s = Local
            .timestamp_millis_opt(ts as i64)
            .single()
            .map_or(0, |d| d.offset().fix().local_minus_utc());
        ts as i64 + i64::from(offset_s) * 1000
    }
}

pub fn format_ts(ts: u64) -> String {
    let secs = local_ms(ts).div_euclid(1000);
    let (h, m) = (secs.div_euclid(3600) % 24, secs.div_euclid(60) % 60);
    format!("{h:02}:{m:02}")
}

/// Giorno (locale) del timestamp, contato dall'epoca.
pub fn day_of(ts: u64) -> i64 {
    local_ms(ts).div_euclid(86_400_000)
}

/// Etichetta del giorno: «Oggi», «Ieri» o «3 dic 2026».
pub fn format_day(ts: u64) -> String {
    let day = day_of(ts);
    let today = day_of(now_ms());
    if day == today {
        return "Oggi".into();
    }
    if day == today - 1 {
        return "Ieri".into();
    }
    // Algoritmo civil_from_days (H. Hinnant).
    let z = day + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    const MESI: [&str; 12] = [
        "gen", "feb", "mar", "apr", "mag", "giu", "lug", "ago", "set", "ott", "nov", "dic",
    ];
    format!("{d} {} {y}", MESI[(m - 1) as usize])
}
