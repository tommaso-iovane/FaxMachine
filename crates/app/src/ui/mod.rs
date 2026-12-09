pub mod admin;
pub mod board;
pub mod call;
pub mod chat;
pub mod emoji;
pub mod files;
pub mod gifs;
pub mod icons;
pub mod login;
pub mod members;
pub mod room;
pub mod settings;
pub mod shell;
#[cfg(feature = "desktop")]
pub mod titlebar;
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

/// Timestamp spostato sull'ora locale (sul web) o lasciato in UTC (nativo).
fn local_ms(ts: u64) -> i64 {
    #[cfg(target_arch = "wasm32")]
    {
        let offset_min = js_sys::Date::new_0().get_timezone_offset();
        ts as i64 - (offset_min * 60_000.0) as i64
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        ts as i64
    }
}

pub fn format_ts(ts: u64) -> String {
    let secs = local_ms(ts).div_euclid(1000);
    let (h, m) = (secs.div_euclid(3600) % 24, secs.div_euclid(60) % 60);
    if cfg!(target_arch = "wasm32") {
        format!("{h:02}:{m:02}")
    } else {
        format!("{h:02}:{m:02} UTC")
    }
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
