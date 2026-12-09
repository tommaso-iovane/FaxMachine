//! Emoji in chat, come su Discord: selettore con categorie e ricerca, `:codice:` nel
//! composer e reazioni ai messaggi.
use dioxus::prelude::*;
use emojis::{Emoji, Group};

use crate::ui::icons::Icon;

/// Emoji più recenti delle versioni Unicode supportate dai sistemi diffusi restano fuori:
/// si vedrebbero come quadratini.
const MAX_UNICODE_MAJOR: u32 = 14;
/// Emoji recenti ricordate.
const MAX_RECENT: usize = 24;
/// Reazioni rapide nella barra del messaggio.
pub const QUICK_REACTIONS: [&str; 4] = ["👍", "❤️", "😂", "🎉"];
/// Suggerimenti `:codice` mostrati al massimo.
const MAX_SHORTCODE_SUGGESTIONS: usize = 8;

fn supported(e: &Emoji) -> bool {
    e.unicode_version().major() <= MAX_UNICODE_MAJOR
}

/// Nome italiano ed emoji rappresentativa di ogni categoria.
fn group_label(g: Group) -> (&'static str, &'static str) {
    match g {
        Group::SmileysAndEmotion => ("Faccine ed emozioni", "😀"),
        Group::PeopleAndBody => ("Persone", "👋"),
        Group::AnimalsAndNature => ("Animali e natura", "🐶"),
        Group::FoodAndDrink => ("Cibo e bevande", "🍕"),
        Group::TravelAndPlaces => ("Viaggi e luoghi", "✈️"),
        Group::Activities => ("Attività", "⚽"),
        Group::Objects => ("Oggetti", "💡"),
        Group::Symbols => ("Simboli", "❤️"),
        Group::Flags => ("Bandiere", "🏳️"),
    }
}

/// Emoji che corrispondono alla ricerca (codice o nome inglese).
fn search(q: &str, limit: usize) -> Vec<&'static Emoji> {
    let q = q.trim().trim_matches(':').to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    let mut starts = Vec::new();
    let mut contains = Vec::new();
    for e in emojis::iter().filter(|e| supported(e)) {
        if e.shortcodes().any(|s| s.starts_with(&q)) {
            starts.push(e);
        } else if e.shortcodes().any(|s| s.contains(&q)) || e.name().contains(&q) {
            contains.push(e);
        }
        if starts.len() >= limit {
            break;
        }
    }
    starts.extend(contains);
    starts.truncate(limit);
    starts
}

/// Ricorda un'emoji tra le recenti.
pub fn remember(emoji: &str) {
    let mut list = crate::persist::load_recent_emoji();
    list.retain(|e| e != emoji);
    list.insert(0, emoji.to_string());
    list.truncate(MAX_RECENT);
    crate::persist::save_recent_emoji(&list);
}

/// Se l'ultima parola della bozza è `:co` (almeno 2 lettere), restituisce `co`.
pub fn shortcode_query(draft: &str) -> Option<&str> {
    if draft.ends_with(char::is_whitespace) {
        return None;
    }
    let token = draft.rsplit(char::is_whitespace).next()?;
    let q = token.strip_prefix(':')?;
    (q.len() >= 2
        && q.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '+' | '-')))
    .then_some(q)
}

/// Suggerimenti per `:codice`: (emoji, codice).
pub fn shortcode_suggestions(q: &str) -> Vec<(String, String)> {
    search(q, MAX_SHORTCODE_SUGGESTIONS)
        .into_iter()
        .filter_map(|e| Some((e.as_str().to_string(), e.shortcode()?.to_string())))
        .collect()
}

/// Sostituisce l'ultima parola `:…` della bozza con l'emoji.
pub fn apply_shortcode(draft: &str, emoji: &str) -> String {
    let cut = draft.rfind(':').unwrap_or(draft.len());
    format!("{}{emoji} ", &draft[..cut])
}

/// Converte i `:codici:` completi in emoji, tranne dentro il codice (`` `…` `` e blocchi).
pub fn replace_shortcodes(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_code = false;
    let mut rest = text;
    while !rest.is_empty() {
        if rest.starts_with('`') {
            // Una sequenza di backtick apre o chiude il codice.
            let n = rest.chars().take_while(|c| *c == '`').count();
            out.push_str(&rest[..n]);
            rest = &rest[n..];
            in_code = !in_code;
            continue;
        }
        if !in_code
            && rest.starts_with(':')
            && let Some(end) = rest[1..].find(':')
        {
            let code = &rest[1..1 + end];
            if !code.is_empty()
                && code
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '+' | '-'))
                && let Some(e) = emojis::get_by_shortcode(code)
            {
                out.push_str(e.as_str());
                rest = &rest[end + 2..];
                continue;
            }
        }
        let c = rest.chars().next().unwrap();
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// Messaggio fatto solo di emoji (al massimo una decina): si mostra in grande.
pub fn only_emoji(body: &str) -> bool {
    let chars: Vec<char> = body.chars().filter(|c| !c.is_whitespace()).collect();
    !chars.is_empty()
        && chars.len() <= 30
        && chars.iter().all(|&c| {
            (c >= '\u{2190}' && !c.is_alphanumeric())
                || matches!(c, '\u{200d}' | '\u{fe0f}' | '\u{20e3}')
        })
        && chars
            .iter()
            .any(|&c| c >= '\u{2190}' && !matches!(c, '\u{200d}' | '\u{fe0f}'))
}

/// Selettore di emoji: recenti, categorie e ricerca. Chiama `on_pick` con l'emoji scelta
/// (e la ricorda tra le recenti); si chiude con Esc o con `on_close`.
#[component]
pub fn EmojiPicker(
    on_pick: EventHandler<String>,
    on_close: EventHandler<()>,
    #[props(default)] title: String,
) -> Element {
    let mut query = use_signal(String::new);
    let recent = use_signal(crate::persist::load_recent_emoji);
    let mut group = use_signal(|| None::<Group>);

    let q = query();
    let results = search(&q, 160);
    let searching = !q.trim().is_empty();
    // Senza recenti si parte dalla prima categoria.
    let current = group().or(recent.read().is_empty().then_some(Group::SmileysAndEmotion));
    let shown: Vec<(String, String)> = if searching {
        results
            .iter()
            .map(|e| (e.as_str().to_string(), e.name().to_string()))
            .collect()
    } else if let Some(g) = current {
        g.emojis()
            .filter(|e| supported(e))
            .map(|e| (e.as_str().to_string(), e.name().to_string()))
            .collect()
    } else {
        recent
            .read()
            .iter()
            .map(|e| {
                let name = emojis::get(e)
                    .map(|x| x.name().to_string())
                    .unwrap_or_default();
                (e.clone(), name)
            })
            .collect()
    };
    let heading = if searching {
        "Risultati".to_string()
    } else {
        current.map_or("Usate di recente".to_string(), |g| {
            group_label(g).0.to_string()
        })
    };

    let pick = move |e: String| {
        remember(&e);
        on_pick.call(e);
    };

    rsx! {
        div { class: "emoji-picker", role: "dialog", aria_label: "Emoji",
            onclick: move |e| e.stop_propagation(),
            onkeydown: move |e: KeyboardEvent| if e.key() == Key::Escape { e.stop_propagation(); on_close.call(()) },
            div { class: "emoji-picker-head",
                if !title.is_empty() { strong { "{title}" } }
                div { class: "input-icon grow",
                    Icon { name: "search" }
                    input { class: "input sm", placeholder: "Cerca emoji (in inglese)…", value: "{query}",
                        onmounted: move |e| async move { let _ = e.set_focus(true).await; },
                        oninput: move |e| query.set(e.value()),
                        onkeydown: move |e: KeyboardEvent| {
                            if e.key() == Key::Enter {
                                e.prevent_default();
                                if let Some(first) = search(&query(), 1).first() {
                                    pick(first.as_str().to_string());
                                }
                            }
                        },
                    }
                }
                button { r#type: "button", class: "icon-btn ghost sm", title: "Chiudi",
                    onclick: move |_| on_close.call(()), Icon { name: "x" } }
            }
            if !searching {
                div { class: "emoji-tabs", role: "tablist",
                    if !recent.read().is_empty() {
                        button { r#type: "button", role: "tab", title: "Usate di recente",
                            class: if current.is_none() { "emoji-tab active" } else { "emoji-tab" },
                            onclick: move |_| group.set(None),
                            Icon { name: "clock" }
                        }
                    }
                    for g in Group::iter() {
                        button { key: "{group_label(g).0}", r#type: "button", role: "tab", title: group_label(g).0,
                            class: if current == Some(g) { "emoji-tab active" } else { "emoji-tab" },
                            onclick: move |_| group.set(Some(g)),
                            "{group_label(g).1}"
                        }
                    }
                }
            }
            div { class: "emoji-section-title", "{heading}" }
            div { class: "emoji-grid",
                if shown.is_empty() {
                    div { class: "emoji-empty muted", "Nessuna emoji trovata" }
                }
                for (e , name) in shown {
                    button { key: "{e}", r#type: "button", class: "emoji-btn", title: "{name}",
                        onclick: {
                            let e = e.clone();
                            move |_| pick(e.clone())
                        },
                        "{e}"
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codici_in_emoji() {
        assert_eq!(replace_shortcodes("ciao :smile: !"), "ciao 😄 !");
        assert_eq!(replace_shortcodes("`:smile:` e :smile:"), "`:smile:` e 😄");
        assert_eq!(replace_shortcodes("ore 10:30:00"), "ore 10:30:00");
        assert_eq!(replace_shortcodes(":nonesiste:"), ":nonesiste:");
        assert_eq!(shortcode_query("ciao :sm"), Some("sm"));
        assert_eq!(shortcode_query("ciao :s"), None);
        assert_eq!(shortcode_query("10:30"), None);
        assert_eq!(apply_shortcode("ciao :sm", "😄"), "ciao 😄 ");
        assert!(!shortcode_suggestions("thumbs").is_empty());
    }

    #[test]
    fn solo_emoji() {
        assert!(only_emoji("😂"));
        assert!(only_emoji("👍🏽 ❤️"));
        assert!(only_emoji("👨‍👩‍👧"));
        assert!(!only_emoji("ciao 😂"));
        assert!(!only_emoji("..."));
        assert!(!only_emoji(""));
    }
}
