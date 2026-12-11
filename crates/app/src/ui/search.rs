//! Ricerca di messaggi e post. I messaggi li cerca il server (`/search`, anche nella
//! cronologia non ancora caricata); i post e i commenti della bacheca, che sono eventi
//! personalizzati e il server non indicizza, si cercano tra quelli già caricati.
//! Un clic su un risultato apre la stanza e porta al messaggio.
use dioxus::prelude::*;

use crate::{
    matrix::{self, ItemKind, TimelineItem},
    store::{History, Store, View},
    ui::{format_day, format_ts, icons::Icon, short_name, user::UserAvatar},
};

/// Attesa dopo l'ultimo tasto prima di chiedere al server.
const DEBOUNCE_MS: u64 = 300;
/// Pagine di cronologia caricate al massimo per raggiungere un messaggio vecchio.
const MAX_JUMP_PAGES: usize = 20;

/// Ricerca aperta: in una stanza (`Some`) o in tutte.
#[derive(Clone, Debug, PartialEq)]
pub struct SearchOpen {
    pub room_id: Option<String>,
}

/// Richiesta di portare la vista a un evento (risultato della ricerca).
#[derive(Clone, Debug, PartialEq)]
pub struct Jump {
    pub room_id: String,
    pub event_id: String,
    pub kind: History,
}

/// Pezzi di testo con le corrispondenze del termine evidenziate (senza HTML).
fn highlight(text: &str, term: &str) -> Vec<(String, bool)> {
    let term = term.trim().to_lowercase();
    if term.is_empty() {
        return vec![(text.to_string(), false)];
    }
    let lower = text.to_lowercase();
    // L'abbassamento può cambiare la lunghezza in byte: in quel caso niente evidenza.
    if lower.len() != text.len() {
        return vec![(text.to_string(), false)];
    }
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(i) = lower[at..].find(&term) {
        let (s, e) = (at + i, at + i + term.len());
        if !text.is_char_boundary(s) || !text.is_char_boundary(e) {
            break;
        }
        if s > at {
            out.push((text[at..s].to_string(), false));
        }
        out.push((text[s..e].to_string(), true));
        at = e;
    }
    out.push((text[at..].to_string(), false));
    out
}

/// Testo breve attorno alla prima corrispondenza.
fn snippet(body: &str, term: &str) -> String {
    let flat: String = body.split_whitespace().collect::<Vec<_>>().join(" ");
    let chars: Vec<char> = flat.chars().collect();
    let lower = flat.to_lowercase();
    let pos = if lower.len() == flat.len() {
        lower
            .find(&term.trim().to_lowercase())
            .filter(|b| flat.is_char_boundary(*b))
            .map(|b| flat[..b].chars().count())
            .unwrap_or(0)
    } else {
        0
    };
    let start = pos.saturating_sub(60);
    let end = (pos + 140).min(chars.len());
    let mut s: String = chars[start..end].iter().collect();
    if start > 0 {
        s.insert(0, '…');
    }
    if end < chars.len() {
        s.push('…');
    }
    s
}

/// Porta la vista all'evento: seleziona la stanza; chat e bacheca fanno il resto.
pub fn go_to(mut store: Store, room_id: String, event_id: String, kind: History) {
    store.selected.set(Some(room_id.clone()));
    store.view.set(View::Rooms);
    store.jump.set(Some(Jump {
        room_id,
        event_id,
        kind,
    }));
}

/// Eseguito dalla chat o dalla bacheca della stanza: carica la cronologia più vecchia
/// finché l'evento non c'è, poi ci scorre.
pub async fn perform_jump(mut store: Store, room_id: String, kind: History) {
    let Some(j) = store.jump.peek().clone() else {
        return;
    };
    if j.room_id != room_id || j.kind != kind {
        return;
    }
    store.jump.set(None);
    store.ensure_history(room_id.clone(), kind).await;
    let present = |store: &Store| {
        store
            .timelines
            .peek()
            .get(&room_id)
            .is_some_and(|l| l.iter().any(|i| i.event_id == j.event_id))
    };
    let mut pages = 0;
    while !present(&store) && store.has_older_peek(&room_id, kind) && pages < MAX_JUMP_PAGES {
        store.load_older(room_id.clone(), kind).await;
        pages += 1;
    }
    if !present(&store) {
        store.set_error("Il messaggio non è più nella cronologia della stanza.");
        return;
    }
    // Un attimo perché la riga venga disegnata.
    let _ = document::eval(
        "await new Promise(r => requestAnimationFrame(() => setTimeout(r, 60))); return 0;",
    )
    .await;
    crate::ui::chat::jump_to(&j.event_id);
}

/// Pannello di ricerca globale (montato nella shell).
#[component]
pub fn SearchPanel() -> Element {
    let mut store = use_context::<Store>();
    let Some(open) = store.search.read().clone() else {
        return rsx! {};
    };
    rsx! {
        SearchDrawer { key: "{open.room_id.clone().unwrap_or_default()}", room_id: open.room_id, on_close: move |_| store.search.set(None) }
    }
}

#[component]
fn SearchDrawer(room_id: Option<String>, on_close: EventHandler<()>) -> Element {
    let store = use_context::<Store>();
    let mut term = use_signal(String::new);
    let mut all_rooms = use_signal(|| room_id.is_none());
    let mut hits = use_signal(Vec::<TimelineItem>::new);
    let mut count = use_signal(|| None::<u64>);
    let mut next = use_signal(|| None::<String>);
    let mut loading = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let mut generation = use_signal(|| 0u64);
    let scope_room = room_id.clone();

    let run = use_callback(move |more: bool| {
        let q = term.peek().trim().to_string();
        let gen_now = *generation.peek() + 1;
        generation.set(gen_now);
        if q.chars().count() < 2 {
            hits.set(Vec::new());
            count.set(None);
            next.set(None);
            loading.set(false);
            return;
        }
        let room = if *all_rooms.peek() {
            None
        } else {
            scope_room.clone()
        };
        let from = if more { next.peek().clone() } else { None };
        loading.set(true);
        spawn(async move {
            if !more {
                matrix_sdk::sleep::sleep(std::time::Duration::from_millis(DEBOUNCE_MS)).await;
                if *generation.peek() != gen_now {
                    return;
                }
            }
            let res = matrix::search_messages(&store.client(), &q, room.as_deref(), from).await;
            if *generation.peek() != gen_now {
                return;
            }
            match res {
                Ok(page) => {
                    if more {
                        hits.write().extend(page.items);
                    } else {
                        hits.set(page.items);
                    }
                    count.set(page.count);
                    next.set(page.next);
                    error.set(None);
                }
                Err(e) => error.set(Some(format!("{e:#}"))),
            }
            loading.set(false);
        });
    });

    let q = term().trim().to_string();
    let rooms = store.rooms.read().clone();
    let room_name = |rid: &str| {
        rooms
            .iter()
            .find(|r| r.room_id == rid)
            .map(|r| r.name.clone())
            .unwrap_or_else(|| "Stanza".into())
    };
    // Post e commenti già caricati che contengono il termine.
    let posts: Vec<(TimelineItem, String, String)> = if q.chars().count() < 2 {
        Vec::new()
    } else {
        let ql = q.to_lowercase();
        let tl = store.timelines.read();
        let mut out = Vec::new();
        for (rid, items) in tl.iter() {
            if !all_rooms() && Some(rid) != room_id.as_ref() {
                continue;
            }
            for i in items {
                match &i.kind {
                    ItemKind::Post { title, body, .. }
                        if title.to_lowercase().contains(&ql)
                            || body.to_lowercase().contains(&ql) =>
                    {
                        let text = if title.to_lowercase().contains(&ql) {
                            title.clone()
                        } else {
                            snippet(body, &q)
                        };
                        out.push((i.clone(), i.event_id.clone(), text));
                    }
                    ItemKind::Comment { post_id, body } if body.to_lowercase().contains(&ql) => {
                        out.push((i.clone(), post_id.clone(), snippet(body, &q)));
                    }
                    _ => {}
                }
            }
        }
        out.sort_by_key(|(i, ..)| std::cmp::Reverse(i.ts));
        out.truncate(30);
        out
    };
    let list = hits();
    let in_room = room_id.is_some();

    rsx! {
        div { class: "drawer-backdrop", onclick: move |_| on_close.call(()) }
        aside { class: "search-drawer", role: "dialog", aria_label: "Cerca",
            onkeydown: move |e: KeyboardEvent| if e.key() == Key::Escape { on_close.call(()) },
            div { class: "search-head",
                div { class: "input-icon grow",
                    Icon { name: "search" }
                    input { class: "input", r#type: "search", placeholder: "Cerca messaggi e post…", value: "{term}",
                        onmounted: move |e| async move { let _ = e.set_focus(true).await; },
                        oninput: move |e| { term.set(e.value()); run.call(false); } }
                }
                button { r#type: "button", class: "icon-btn ghost sm", title: "Chiudi (Esc)",
                    onclick: move |_| on_close.call(()), Icon { name: "x" } }
            }
            if in_room {
                div { class: "search-scope segmented sm",
                    button { r#type: "button", class: if !all_rooms() { "seg active" } else { "seg" },
                        onclick: move |_| { all_rooms.set(false); run.call(false); }, "Questa stanza" }
                    button { r#type: "button", class: if all_rooms() { "seg active" } else { "seg" },
                        onclick: move |_| { all_rooms.set(true); run.call(false); }, "Tutte le stanze" }
                }
            }
            div { class: "search-results",
                if q.chars().count() < 2 {
                    div { class: "search-empty muted", "Scrivi almeno 2 caratteri." }
                } else {
                    if !posts.is_empty() {
                        div { class: "nav-label", span { "Bacheca" } }
                        for (item , target , text) in posts {
                            button { key: "p{item.event_id}", r#type: "button", class: "search-hit",
                                onclick: {
                                    let (rid, target) = (item.room_id.clone(), target.clone());
                                    move |_| { go_to(store, rid.clone(), target.clone(), History::Board); on_close.call(()); }
                                },
                                UserAvatar { user_id: item.sender.clone(), size: "sm", interactive: false }
                                div { class: "search-hit-body",
                                    div { class: "search-hit-meta",
                                        strong { "{short_name(&item.sender)}" }
                                        span { class: "muted",
                                            if matches!(item.kind, ItemKind::Comment { .. }) { "commento · " } else { "post · " }
                                            if all_rooms() { "{room_name(&item.room_id)} · " }
                                            "{format_day(item.ts)} {format_ts(item.ts)}"
                                        }
                                    }
                                    p { class: "search-hit-text",
                                        for (k , (part , hit)) in highlight(&text, &q).into_iter().enumerate() {
                                            if hit { mark { key: "{k}", "{part}" } } else { span { key: "{k}", "{part}" } }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    div { class: "nav-label",
                        span { "Messaggi" }
                        if let Some(n) = count() { span { class: "muted", "{n}" } }
                    }
                    if let Some(e) = error() {
                        div { class: "search-empty danger", "Ricerca non riuscita: {e}" }
                    } else if list.is_empty() && !loading() {
                        div { class: "search-empty muted", "Nessun messaggio trovato. Le stanze cifrate non si possono cercare sul server." }
                    }
                    for item in list {
                        if let ItemKind::Message { body, file, .. } = &item.kind {
                            button { key: "m{item.event_id}", r#type: "button", class: "search-hit",
                                onclick: {
                                    let (rid, eid) = (item.room_id.clone(), item.event_id.clone());
                                    move |_| { go_to(store, rid.clone(), eid.clone(), History::Chat); on_close.call(()); }
                                },
                                UserAvatar { user_id: item.sender.clone(), size: "sm", interactive: false }
                                div { class: "search-hit-body",
                                    div { class: "search-hit-meta",
                                        strong { "{short_name(&item.sender)}" }
                                        span { class: "muted",
                                            if all_rooms() { "{room_name(&item.room_id)} · " }
                                            "{format_day(item.ts)} {format_ts(item.ts)}"
                                        }
                                    }
                                    p { class: "search-hit-text",
                                        {
                                            let text = match file { Some(f) => format!("📎 {}", f.name), None => snippet(body, &q) };
                                            rsx! {
                                                for (k , (part , hit)) in highlight(&text, &q).into_iter().enumerate() {
                                                    if hit { mark { key: "{k}", "{part}" } } else { span { key: "{k}", "{part}" } }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    if loading() {
                        div { class: "search-empty muted", Icon { name: "loader", class: "spin" } " Ricerca…" }
                    } else if next().is_some() {
                        button { r#type: "button", class: "btn ghost sm search-more", onclick: move |_| run.call(true), "Altri risultati" }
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
    fn evidenzia_senza_distinguere_maiuscole() {
        let h = highlight("Ciao ciao mondo", "CIAO");
        assert_eq!(
            h,
            vec![
                ("Ciao".to_string(), true),
                (" ".to_string(), false),
                ("ciao".to_string(), true),
                (" mondo".to_string(), false),
            ]
        );
        assert_eq!(highlight("abc", ""), vec![("abc".to_string(), false)]);
    }

    #[test]
    fn frammento_attorno_alla_parola() {
        let long = format!("{} parola {}", "a ".repeat(100), "b ".repeat(100));
        let s = snippet(&long, "parola");
        assert!(s.starts_with('…') && s.ends_with('…') && s.contains("parola"));
    }
}
