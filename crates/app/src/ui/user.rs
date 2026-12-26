//! Utenti: avatar con lo stato online (come su Discord), menu col clic destro e pagina
//! del profilo con foto, descrizione in markdown e ora locale.
use dioxus::prelude::*;

use crate::{
    markdown,
    matrix::{self, Presence, PresenceKind},
    net::now_ms,
    store::{Store, View},
    ui::{
        call::{CallUserControls, focus_room_call, join_with_prefs},
        copy_text,
        icons::{Avatar, Icon},
        short_name,
    },
};

/// Posizione del menu contestuale di un utente (coordinate della finestra).
#[derive(Clone, Debug, PartialEq)]
pub struct UserMenuAt {
    pub user_id: String,
    pub x: f64,
    pub y: f64,
}

pub(crate) fn my_id(store: &Store) -> String {
    store
        .client
        .peek()
        .as_ref()
        .and_then(|c| c.user_id().map(|u| u.to_string()))
        .unwrap_or_default()
}

/// Apre il menu dell'utente dove si è fatto clic destro.
pub(crate) fn open_menu(mut store: Store, user_id: &str, e: &MouseEvent) {
    e.prevent_default();
    e.stop_propagation();
    let p = e.client_coordinates();
    store.user_menu.set(Some(UserMenuAt {
        user_id: user_id.to_string(),
        x: p.x,
        y: p.y,
    }));
}

/// Etichetta dello stato: «Online», «Assente», «Offline · visto 5 min fa».
pub fn presence_label(p: Option<&Presence>) -> String {
    match p.map(|p| (p.kind, p.last_active)) {
        Some((PresenceKind::Online, _)) => "Online".into(),
        Some((PresenceKind::Idle, _)) => "Assente".into(),
        Some((PresenceKind::Offline, Some(t))) => format!("Offline · visto {}", ago(t)),
        _ => "Offline".into(),
    }
}

/// «adesso», «5 min fa», «3 h fa», «2 giorni fa».
fn ago(ts: u64) -> String {
    let s = now_ms().saturating_sub(ts) / 1000;
    match s {
        0..60 => "adesso".into(),
        60..3600 => format!("{} min fa", s / 60),
        3600..86_400 => format!("{} h fa", s / 3600),
        86_400..172_800 => "ieri".into(),
        _ => format!("{} giorni fa", s / 86_400),
    }
}

/// Pallino dello stato. Offline si vede solo con `show_offline` (elenchi di persone).
#[component]
pub fn PresenceDot(user_id: String, #[props(default)] show_offline: bool) -> Element {
    let store = use_context::<Store>();
    let presence = store.presence.read();
    let p = presence.get(&user_id);
    let kind = p.map(|p| p.kind).unwrap_or_default();
    if kind == PresenceKind::Offline && !show_offline {
        return rsx! {};
    }
    let class = match kind {
        PresenceKind::Online => "online",
        PresenceKind::Idle => "idle",
        PresenceKind::Offline => "offline",
    };
    let label = presence_label(p);
    rsx! {
        span { class: "presence-dot {class}", title: "{label}", aria_label: "{label}" }
    }
}

/// Avatar di un utente con lo stato. Clic: profilo; clic destro: menu dell'utente.
/// Con `interactive: false` (dentro un altro pulsante) mostra solo avatar e stato.
#[component]
pub fn UserAvatar(
    user_id: String,
    #[props(default)] label: Option<String>,
    #[props(default = "md")] size: &'static str,
    #[props(default = true)] interactive: bool,
    #[props(default)] show_offline: bool,
) -> Element {
    let mut store = use_context::<Store>();
    let label = label.unwrap_or_else(|| short_name(&user_id));
    let inner = rsx! {
        Avatar { seed: user_id.clone(), label, size }
        PresenceDot { user_id: user_id.clone(), show_offline }
    };
    if !interactive {
        return rsx! {
            span { class: "avatar-wrap avatar-wrap-{size}", {inner} }
        };
    }
    let (uid_click, uid_menu) = (user_id.clone(), user_id.clone());
    rsx! {
        button {
            r#type: "button",
            class: "avatar-wrap avatar-wrap-{size} user-btn",
            title: "Profilo di {short_name(&user_id)}",
            onclick: move |e| {
                e.stop_propagation();
                store.profile.set(Some(uid_click.clone()));
            },
            oncontextmenu: move |e| open_menu(store, &uid_menu, &e),
            {inner}
        }
    }
}

/// Nome di un utente in chat: clic per il profilo, clic destro per il menu.
#[component]
pub fn UserName(user_id: String) -> Element {
    let mut store = use_context::<Store>();
    let (uid_click, uid_menu) = (user_id.clone(), user_id.clone());
    rsx! {
        button {
            r#type: "button",
            class: "user-name",
            onclick: move |_| store.profile.set(Some(uid_click.clone())),
            oncontextmenu: move |e| open_menu(store, &uid_menu, &e),
            "{short_name(&user_id)}"
        }
    }
}

/// Apre (o crea) il messaggio diretto con l'utente ed entra nella sua chiamata.
fn call_user(store: Store, user_id: String) {
    dioxus::core::spawn_forever(async move {
        if !store.open_dm(&user_id).await {
            return;
        }
        let Some(rid) = store.selected.peek().clone() else {
            return;
        };
        match join_with_prefs(store, rid.clone()).await {
            Ok(()) => focus_room_call(store, rid),
            Err(e) => store.set_error(format!("Impossibile avviare la chiamata: {e:#}")),
        }
    });
}

/// Segna come letto il messaggio diretto con l'utente (badge e ricevuta di lettura).
fn mark_read(mut store: Store, dm: String) {
    store.unread.write().remove(&dm);
    dioxus::core::spawn_forever(async move {
        if let Some(room) = store.report(matrix::room(&store.client(), &dm)) {
            store.report(matrix::mark_read(&room).await);
        }
    });
}

/// Menu contestuale globale di un utente (montato nella shell).
#[component]
pub fn UserMenu() -> Element {
    let mut store = use_context::<Store>();
    let Some(at) = store.user_menu.read().clone() else {
        return rsx! {};
    };
    let me = my_id(&store);
    let uid = at.user_id.clone();
    let is_me = uid == me;
    let bot = store.bot().unwrap_or_default();
    let dm = store
        .rooms
        .read()
        .iter()
        .find(|r| r.dm.as_deref() == Some(uid.as_str()) && !r.invited)
        .map(|r| r.room_id.clone());
    let unread = dm
        .as_ref()
        .and_then(|d| store.unread.read().get(d).copied())
        .unwrap_or(0);
    // È nella chiamata in cui sono anch'io: niente «Chiama», ma volume e silenzia.
    let (call_room, in_my_call) = {
        let call = store.call.read();
        let p = call
            .media
            .participants
            .iter()
            .find(|p| p.user == uid && !p.local)
            .cloned();
        (call.room_id.clone(), p)
    };
    let mut close = move || store.user_menu.set(None);
    // Il menu resta dentro la finestra anche vicino ai bordi.
    let height = if in_my_call.is_some() { 26 } else { 16 };
    let style = format!(
        "left: min({}px, calc(100vw - 15rem)); top: max(.5rem, min({}px, calc(100vh - {height}rem)));",
        at.x, at.y
    );
    rsx! {
        div { class: "menu-backdrop",
            onclick: move |_| close(),
            oncontextmenu: move |e| { e.prevent_default(); close(); },
        }
        div { class: "context-menu", role: "menu", style: "{style}",
            onkeydown: move |e: KeyboardEvent| if e.key() == Key::Escape { close() },
            div { class: "context-menu-head",
                UserAvatar { user_id: uid.clone(), size: "sm", interactive: false, show_offline: true }
                div { class: "list-meta",
                    strong { "{short_name(&uid)}" }
                    span { "{presence_label(store.presence.read().get(&uid))}" }
                }
            }
            button { r#type: "button", class: "menu-item", role: "menuitem",
                onmounted: move |e| async move { let _ = e.set_focus(true).await; },
                onclick: {
                    let uid = uid.clone();
                    move |_| { close(); store.profile.set(Some(uid.clone())); }
                },
                Icon { name: "user" } "Visualizza profilo"
            }
            if !is_me && uid != bot {
                button { r#type: "button", class: "menu-item", role: "menuitem",
                    onclick: {
                        let uid = uid.clone();
                        move |_| {
                            close();
                            let uid = uid.clone();
                            dioxus::core::spawn_forever(async move { store.open_dm(&uid).await; });
                        }
                    },
                    Icon { name: "chat" } "Messaggio"
                }
                if in_my_call.is_some() {
                    button { r#type: "button", class: "menu-item", role: "menuitem", disabled: true,
                        title: "È già nella tua chiamata",
                        Icon { name: "phone-call" } "Già in chiamata con te"
                    }
                } else if call_room.is_some() {
                    // Sono in chiamata: la persona si aggiunge a questa invece di lasciarla.
                    button { r#type: "button", class: "menu-item", role: "menuitem",
                        title: "Fai squillare questa persona nella tua chiamata",
                        onclick: {
                            let uid = uid.clone();
                            move |_| { close(); crate::ui::call::add_to_call(store, uid.clone()); }
                        },
                        Icon { name: "user-plus" } "Aggiungi alla chiamata"
                    }
                } else {
                    button { r#type: "button", class: "menu-item", role: "menuitem",
                        onclick: {
                            let uid = uid.clone();
                            move |_| { close(); call_user(store, uid.clone()); }
                        },
                        Icon { name: "phone" } "Chiama"
                    }
                }
                button { r#type: "button", class: "menu-item", role: "menuitem",
                    disabled: dm.is_none(),
                    title: if dm.is_none() { "Nessun messaggio diretto con questa persona" } else { "" },
                    onclick: {
                        let dm = dm.clone();
                        move |_| {
                            close();
                            if let Some(d) = dm.clone() { mark_read(store, d); }
                        }
                    },
                    Icon { name: "check" } "Segna tutto come letto"
                    if unread > 0 { span { class: "badge", "{unread}" } }
                }
            }
            if is_me {
                button { r#type: "button", class: "menu-item", role: "menuitem",
                    onclick: move |_| { close(); store.view.set(View::Settings); },
                    Icon { name: "settings" } "Modifica profilo"
                }
            }
            if let (Some(rid), Some(p)) = (call_room, in_my_call) {
                CallUserControls { key: "{p.id}", room_id: rid, participant: p }
            }
            div { class: "menu-sep" }
            button { r#type: "button", class: "menu-item", role: "menuitem",
                onclick: {
                    let uid = uid.clone();
                    move |_| {
                        close();
                        let uid = uid.clone();
                        spawn(async move { copy_text(&uid).await; });
                    }
                },
                Icon { name: "copy" } "Copia ID utente"
            }
        }
    }
}

/// Ora corrente nel fuso `tz` (IANA), dal motore JS della pagina, che conosce i fusi.
async fn time_in(tz: &str) -> Option<String> {
    let tz = serde_json::to_string(tz).ok()?;
    document::eval(&format!(
        "try {{ return new Date().toLocaleTimeString('it-IT', {{ timeZone: {tz}, hour: '2-digit', minute: '2-digit' }}); }} catch (_) {{ return null; }}"
    ))
    .await
    .ok()?
    .as_str()
    .map(str::to_string)
}

/// Pagina del profilo di un utente (dialogo globale).
#[component]
pub fn ProfileDialog() -> Element {
    let mut store = use_context::<Store>();
    let Some(uid) = store.profile.read().clone() else {
        return rsx! {};
    };
    rsx! {
        ProfileCard { key: "{uid}", user_id: uid, on_close: move |_| store.profile.set(None) }
    }
}

#[component]
fn ProfileCard(user_id: String, on_close: EventHandler<()>) -> Element {
    let mut store = use_context::<Store>();
    let uid = user_id.clone();
    let profile = use_resource(move || {
        let uid = uid.clone();
        async move { matrix::user_profile(&store.client(), &uid).await.ok() }
    });
    // La presenza arriva con la sync; se non c'è ancora (utente senza stanze in comune
    // da poco) la si chiede al server.
    let uid = user_id.clone();
    use_hook(move || {
        if !store.presence.peek().contains_key(&uid) {
            spawn(async move {
                if let Ok(p) = matrix::presence_of(&store.client(), &uid).await {
                    store.presence.write().insert(uid.clone(), p);
                }
            });
        }
    });
    let tz = profile.read().clone().flatten().and_then(|p| p.tz);
    let local_time = use_resource(move || {
        let tz = tz.clone();
        async move { time_in(&tz?).await }
    });

    let me = my_id(&store);
    let is_me = user_id == me;
    let p = profile.read().clone().flatten().unwrap_or_default();
    let name = p.name.clone().unwrap_or_else(|| short_name(&user_id));
    let presence = presence_label(store.presence.read().get(&user_id));
    let status = store
        .presence
        .read()
        .get(&user_id)
        .and_then(|p| p.status.clone());
    let bio_html = p.bio.as_deref().map(|b| markdown::render(b, &[]));
    let h = crate::ui::icons::hue(&user_id);
    rsx! {
        div { class: "modal-backdrop", onclick: move |_| on_close.call(()),
            div { class: "modal profile-card", role: "dialog", aria_label: "Profilo di {name}",
                onclick: move |e| e.stop_propagation(),
                onkeydown: move |e: KeyboardEvent| if e.key() == Key::Escape { on_close.call(()) },
                div { class: "profile-banner", style: "--h:{h}",
                    button { r#type: "button", class: "icon-btn ghost sm profile-close", title: "Chiudi (Esc)",
                        onmounted: move |e| async move { let _ = e.set_focus(true).await; },
                        onclick: move |_| on_close.call(()), Icon { name: "x" } }
                }
                div { class: "profile-body",
                    div { class: "profile-avatar",
                        UserAvatar { user_id: user_id.clone(), label: name.clone(), size: "xl", interactive: false, show_offline: true }
                    }
                    h2 { class: "profile-name", "{name}" }
                    div { class: "profile-id muted", "{user_id}" }
                    div { class: "profile-presence", "{presence}" }
                    if let Some(s) = status { div { class: "profile-status", "{s}" } }
                    if profile.read().is_none() {
                        div { class: "profile-section",
                            span { class: "skeleton line" }
                            span { class: "skeleton line" }
                        }
                    } else {
                        div { class: "profile-section",
                            h3 { "Su di me" }
                            if let Some(html) = bio_html {
                                div { class: "md profile-bio", dangerous_inner_html: html }
                            } else {
                                p { class: "muted",
                                    if is_me { "Non hai ancora scritto una descrizione: aggiungila da Impostazioni → Profilo." }
                                    else { "Nessuna descrizione." }
                                }
                            }
                        }
                        if let Some(t) = local_time.read().clone().flatten() {
                            div { class: "profile-section",
                                h3 { "Ora locale" }
                                p { "{t}" span { class: "muted", " · {p.tz.clone().unwrap_or_default()}" } }
                            }
                        }
                    }
                    div { class: "row profile-actions",
                        if is_me {
                            button { class: "btn primary",
                                onclick: move |_| { on_close.call(()); store.view.set(View::Settings); },
                                Icon { name: "settings" } "Modifica profilo"
                            }
                        } else {
                            button { class: "btn primary",
                                onclick: {
                                    let uid = user_id.clone();
                                    move |_| {
                                        on_close.call(());
                                        let uid = uid.clone();
                                        dioxus::core::spawn_forever(async move { store.open_dm(&uid).await; });
                                    }
                                },
                                Icon { name: "chat" } "Messaggio"
                            }
                            button { class: "btn",
                                onclick: {
                                    let uid = user_id.clone();
                                    move |_| { on_close.call(()); call_user(store, uid.clone()); }
                                },
                                Icon { name: "phone" } "Chiama"
                            }
                        }
                    }
                }
            }
        }
    }
}
