use dioxus::prelude::*;

use crate::{
    matrix,
    store::{Store, View},
    ui::{
        EmptyState,
        admin::AdminPanel,
        call::{CallDock, CallPill, IncomingCallBanner},
        icons::{Avatar, Icon},
        room::RoomView,
        settings::SettingsPage,
        short_name,
    },
};

#[component]
pub fn Shell() -> Element {
    let mut store = use_context::<Store>();
    let mut creating = use_signal(|| false);
    let mut new_dm = use_signal(|| false);
    let mut sidebar_open = use_signal(|| store.selected.peek().is_none());
    let mut filter = use_signal(String::new);
    let mut dark = store.dark;
    // Aprendo una stanza i suoi DM e menzioni non letti si azzerano.
    use_effect(move || {
        let selected = store.selected.read().clone();
        if *store.view.read() == View::Rooms
            && let Some(rid) = selected
            && store.unread.peek().contains_key(&rid)
        {
            store.unread.write().remove(&rid);
        }
    });
    // Ricorda l'ultima stanza aperta, per riaprirla al prossimo accesso.
    use_effect(move || {
        let selected = store.selected.read().clone();
        if let Some(uid) = store.client.peek().as_ref().and_then(|c| c.user_id()) {
            crate::persist::save_last_room(uid.as_str(), selected.as_deref());
        }
    });
    use_hook(move || {
        spawn(async move {
            if let Ok(v) =
                document::eval("return window.faxTheme ? window.faxTheme.isDark() : false").await
            {
                dark.set(v.as_bool().unwrap_or(false));
            }
        });
    });

    let is_admin = store.api.read().as_ref().is_some_and(|a| a.is_admin());
    let me = store
        .client
        .read()
        .as_ref()
        .and_then(|c| c.user_id().map(|u| u.to_string()))
        .unwrap_or_default();
    let q = filter().trim().to_lowercase();
    let (dms, rooms): (Vec<_>, Vec<_>) = store
        .rooms
        .read()
        .iter()
        .filter(|r| q.is_empty() || r.name.to_lowercase().contains(&q))
        .cloned()
        .partition(|r| r.dm.is_some());
    let invites = rooms.iter().filter(|r| r.invited).count();
    let selected = store.selected.read().clone();
    let view = *store.view.read();
    let unread = store.unread.read().clone();
    let theme_icon: &'static str = if dark() { "sun" } else { "moon" };
    let my_name = store
        .display_name
        .read()
        .clone()
        .unwrap_or_else(|| short_name(&me));

    rsx! {
        div { class: "shell",
            if sidebar_open() {
                div { class: "sidebar-backdrop", onclick: move |_| sidebar_open.set(false) }
            }
            aside { class: if sidebar_open() { "sidebar open" } else { "sidebar" },
                div { class: "sidebar-head",
                    div { class: "brand",
                        span { class: "brand-mark", Icon { name: "logo" } }
                        span { "Fax Machine" }
                    }
                    button { class: "icon-btn ghost sm only-mobile", title: "Chiudi menu",
                        onclick: move |_| sidebar_open.set(false), Icon { name: "x" } }
                }
                div { class: "sidebar-search",
                    div { class: "input-icon",
                        Icon { name: "search" }
                        input { class: "input sm", placeholder: "Cerca stanze e persone…", value: "{filter}",
                            oninput: move |e| filter.set(e.value()) }
                    }
                }
                div { class: "nav-label",
                    span { "Stanze" }
                    if invites > 0 { span { class: "pill primary", "{invites} inviti" } }
                    button { class: "icon-btn ghost xs", title: "Nuova stanza",
                        onclick: move |_| creating.set(true), Icon { name: "plus" } }
                }
                ul { class: "room-list",
                    if rooms.is_empty() {
                        li { class: "room-list-empty",
                            if q.is_empty() { "Nessuna stanza" } else { "Nessun risultato" }
                        }
                    }
                    for r in rooms {
                        li { key: "{r.room_id}",
                            button {
                                class: if view == View::Rooms && selected.as_deref() == Some(r.room_id.as_str()) { "nav-item active" } else { "nav-item" },
                                onclick: {
                                    let id = r.room_id.clone();
                                    move |_| {
                                        store.selected.set(Some(id.clone()));
                                        store.view.set(View::Rooms);
                                        sidebar_open.set(false);
                                    }
                                },
                                Avatar { seed: r.room_id.clone(), label: r.name.clone(), size: "sm", square: true }
                                span { class: "nav-text", "{r.name}" }
                                if let Some(n) = unread.get(&r.room_id) {
                                    span { class: "badge", title: "Menzioni non lette", "{n}" }
                                }
                                if r.invited { span { class: "dot", title: "Invito in attesa" } }
                            }
                        }
                    }
                }
                div { class: "nav-label",
                    span { "Messaggi diretti" }
                    button { class: "icon-btn ghost xs", title: "Nuovo messaggio",
                        onclick: move |_| new_dm.set(true), Icon { name: "plus" } }
                }
                ul { class: "room-list",
                    if dms.is_empty() {
                        li { class: "room-list-empty",
                            if q.is_empty() { "Nessuna conversazione" } else { "Nessun risultato" }
                        }
                    }
                    for r in dms {
                        li { key: "{r.room_id}",
                            button {
                                class: if view == View::Rooms && selected.as_deref() == Some(r.room_id.as_str()) { "nav-item active" } else { "nav-item" },
                                title: r.dm.clone().unwrap_or_default(),
                                onclick: {
                                    let id = r.room_id.clone();
                                    move |_| {
                                        store.selected.set(Some(id.clone()));
                                        store.view.set(View::Rooms);
                                        sidebar_open.set(false);
                                    }
                                },
                                Avatar { seed: r.dm.clone().unwrap_or_default(), label: r.name.clone(), size: "sm" }
                                span { class: "nav-text", "{r.name}" }
                                if let Some(n) = unread.get(&r.room_id) {
                                    span { class: "badge", title: "Messaggi non letti", "{n}" }
                                }
                                if r.invited { span { class: "dot", title: "Nuova conversazione" } }
                            }
                        }
                    }
                }
                div { class: "sidebar-foot",
                    if is_admin {
                        button { class: if view == View::Admin { "nav-item active" } else { "nav-item" },
                            onclick: move |_| { store.view.set(View::Admin); sidebar_open.set(false); },
                            span { class: "nav-icon", Icon { name: "shield" } }
                            span { class: "nav-text", "Amministrazione" }
                        }
                    }
                    button { class: "nav-item",
                        onclick: move |_| async move {
                            if let Ok(v) = document::eval("return window.faxTheme.toggle()").await {
                                dark.set(v.as_bool().unwrap_or(!dark()));
                            }
                        },
                        span { class: "nav-icon", Icon { name: theme_icon } }
                        span { class: "nav-text", if dark() { "Tema chiaro" } else { "Tema scuro" } }
                    }
                    CallDock {}
                    div { class: if view == View::Settings { "user-card active" } else { "user-card" },
                        button { class: "user-card-main", title: "Impostazioni account",
                            onclick: move |_| { store.view.set(View::Settings); sidebar_open.set(false); },
                            Avatar { seed: me.clone(), label: my_name.clone(), size: "sm" }
                            div { class: "user-meta",
                                strong { "{my_name}" }
                                span { "{me}" }
                            }
                        }
                        button { class: "icon-btn ghost sm", title: "Impostazioni",
                            onclick: move |_| { store.view.set(View::Settings); sidebar_open.set(false); },
                            Icon { name: "settings" }
                        }
                        button { class: "icon-btn ghost sm", title: "Esci",
                            onclick: move |_| async move { store.logout().await },
                            Icon { name: "logout" }
                        }
                    }
                }
            }
            main { class: "content",
                if !(store.online)() {
                    div { class: "offline-pill", role: "status",
                        Icon { name: "loader", class: "spin" }
                        "Connessione assente, riprovo…"
                    }
                }
                div { class: "mobile-bar",
                    button { class: "icon-btn ghost", title: "Menu", onclick: move |_| sidebar_open.set(true),
                        Icon { name: "menu" }
                        if invites > 0 { span { class: "dot abs" } }
                    }
                    div { class: "brand",
                        span { class: "brand-mark", Icon { name: "logo" } }
                        span { "Fax Machine" }
                    }
                    CallPill {}
                }
                match view {
                    View::Admin => rsx! { AdminPanel {} },
                    View::Settings => rsx! { SettingsPage {} },
                    View::Rooms => match selected {
                        Some(id) => rsx! { RoomView { key: "{id}", room_id: id.clone() } },
                        None => rsx! {
                            EmptyState {
                                icon: "sparkles",
                                title: "Benvenuto su Fax Machine",
                                text: "Scegli una stanza o una conversazione dalla barra laterale, oppure scrivi direttamente a qualcuno per chattare e chiamarlo.",
                                div { class: "row center",
                                    button { class: "btn", onclick: move |_| new_dm.set(true),
                                        Icon { name: "chat" } "Nuovo messaggio"
                                    }
                                    button { class: "btn primary", onclick: move |_| creating.set(true),
                                        Icon { name: "plus" } "Nuova stanza"
                                    }
                                }
                            }
                        },
                    },
                }
            }
            IncomingCallBanner {}
            crate::ui::verify::VerificationDialog {}
            if creating() {
                CreateRoomDialog { on_close: move |_| creating.set(false) }
            }
            if new_dm() {
                NewDmDialog { on_close: move |_| new_dm.set(false) }
            }
        }
    }
}

#[component]
fn CreateRoomDialog(on_close: EventHandler<()>) -> Element {
    let mut store = use_context::<Store>();
    let mut name = use_signal(String::new);
    let mut topic = use_signal(String::new);
    let mut invites = use_signal(String::new);
    let mut encrypted = use_signal(|| false);
    let mut busy = use_signal(|| false);

    let submit = move |evt: FormEvent| {
        evt.prevent_default();
        busy.set(true);
        spawn(async move {
            let client = store.client();
            let mut inv: Vec<String> = invites()
                .split([',', ' ', '\n'])
                .filter(|s| !s.trim().is_empty())
                .map(str::to_string)
                .collect();
            // Il servizio backend deve essere membro per file e chiamate.
            if let Some(bot) = store.api.read().as_ref().and_then(|a| a.service_user_id()) {
                inv.push(bot);
            }
            if let Some(id) = store
                .report(matrix::create_room(&client, &name(), &topic(), &inv, encrypted()).await)
            {
                store.selected.set(Some(id));
                store.view.set(View::Rooms);
                on_close.call(());
            }
            busy.set(false);
        });
    };

    rsx! {
        div { class: "modal-backdrop", onclick: move |_| on_close.call(()),
            form { class: "modal", onclick: move |e| e.stop_propagation(), onsubmit: submit,
                div { class: "modal-head",
                    div {
                        h2 { "Nuova stanza" }
                        p { class: "muted", "Uno spazio con chat, bacheca, file e chiamate." }
                    }
                    button { r#type: "button", class: "icon-btn ghost sm", title: "Chiudi",
                        onclick: move |_| on_close.call(()), Icon { name: "x" } }
                }
                div { class: "modal-body",
                    div { class: "field",
                        label { r#for: "rn", "Nome" }
                        input { id: "rn", class: "input", value: "{name}", required: true, placeholder: "Es. Progetto Alfa",
                            oninput: move |e| name.set(e.value()) }
                    }
                    div { class: "field",
                        label { r#for: "rt", "Descrizione ", span { class: "muted", "(facoltativa)" } }
                        input { id: "rt", class: "input", value: "{topic}", placeholder: "Di cosa si parla qui?",
                            oninput: move |e| topic.set(e.value()) }
                    }
                    div { class: "field",
                        label { r#for: "ri", "Invita" }
                        textarea { id: "ri", class: "input", rows: 2, value: "{invites}", placeholder: "@mario:example.org, @anna:example.org",
                            oninput: move |e| invites.set(e.value()) }
                        span { class: "hint", "MXID separati da virgola o spazio." }
                    }
                    label { class: "switch-row",
                        span { class: "switch-text",
                            strong { Icon { name: "lock" } " Cifratura end-to-end" }
                            span { class: "muted", "Per chat e bacheca. Non si può disattivare in seguito." }
                        }
                        input { r#type: "checkbox", class: "switch", checked: encrypted(),
                            onchange: move |e| encrypted.set(e.checked()) }
                    }
                }
                div { class: "modal-foot",
                    button { r#type: "button", class: "btn", onclick: move |_| on_close.call(()), "Annulla" }
                    button { r#type: "submit", class: "btn primary", disabled: busy(),
                        if busy() { Icon { name: "loader", class: "spin" } "Creazione…" } else { "Crea stanza" }
                    }
                }
            }
        }
    }
}

/// Avvia un messaggio diretto: cerca un utente nella directory del server oppure
/// accetta un MXID scritto per intero.
#[component]
fn NewDmDialog(on_close: EventHandler<()>) -> Element {
    let store = use_context::<Store>();
    let mut query = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let me = store
        .client
        .peek()
        .as_ref()
        .and_then(|c| c.user_id().map(|u| u.to_string()))
        .unwrap_or_default();
    // Rubrica del server, caricata una volta; se il backend non risponde si ripiega
    // sulla directory Matrix, che però mostra solo chi condivide già una stanza.
    let directory = use_resource(move || async move {
        let api = store.api.peek().clone()?;
        api.directory().await.ok()
    });
    let fallback = use_resource(move || async move {
        let q = query().trim().to_string();
        if q.is_empty() || matches!(*directory.peek(), Some(Some(_))) {
            return Vec::new();
        }
        let client = store.client.peek().clone();
        match client {
            Some(c) => matrix::search_users(&c, &q).await.unwrap_or_default(),
            None => Vec::new(),
        }
    });
    let bot = store.bot().unwrap_or_default();
    let typed = query().trim().to_string();
    let needle = typed.to_lowercase();
    let loading = directory.read().is_none();
    let mut list: Vec<matrix::MemberInfo> = match directory.read().as_ref() {
        Some(Some(users)) => users
            .iter()
            .map(|u| matrix::MemberInfo {
                name: u
                    .displayname
                    .clone()
                    .unwrap_or_else(|| short_name(&u.user_id)),
                user_id: u.user_id.clone(),
                power: 0,
            })
            .filter(|u| {
                needle.is_empty()
                    || u.name.to_lowercase().contains(&needle)
                    || u.user_id.to_lowercase().contains(&needle)
            })
            .collect(),
        _ => fallback.read().clone().unwrap_or_default(),
    };
    list.retain(|u| u.user_id != me && u.user_id != bot);
    // Un MXID completo scritto a mano, anche se la rubrica non lo contiene.
    if typed.starts_with('@')
        && typed.contains(':')
        && typed != me
        && !list.iter().any(|u| u.user_id == typed)
    {
        list.insert(
            0,
            matrix::MemberInfo {
                user_id: typed.clone(),
                name: short_name(&typed),
                power: 0,
            },
        );
    }

    let mut start = move |uid: String| {
        busy.set(true);
        spawn(async move {
            if store.open_dm(&uid).await {
                on_close.call(());
            }
            busy.set(false);
        });
    };

    rsx! {
        div { class: "modal-backdrop", onclick: move |_| on_close.call(()),
            div { class: "modal", onclick: move |e| e.stop_propagation(),
                div { class: "modal-head",
                    div {
                        h2 { "Nuovo messaggio" }
                        p { class: "muted", "Chatta e chiama una persona direttamente, senza creare una stanza." }
                    }
                    button { r#type: "button", class: "icon-btn ghost sm", title: "Chiudi",
                        onclick: move |_| on_close.call(()), Icon { name: "x" } }
                }
                div { class: "modal-body",
                    div { class: "input-icon",
                        Icon { name: "search" }
                        input { class: "input", value: "{query}", autofocus: true,
                            placeholder: "Nome utente o @utente:server",
                            oninput: move |e| query.set(e.value()) }
                    }
                    div { class: "list-card",
                        if loading {
                            div { class: "room-list-empty", "Caricamento…" }
                        } else if list.is_empty() && typed.is_empty() {
                            div { class: "room-list-empty", "Scrivi un nome o un MXID per cercare." }
                        } else if list.is_empty() {
                            div { class: "room-list-empty", "Nessun utente trovato." }
                        }
                        for u in list {
                            button { key: "{u.user_id}", r#type: "button", class: "list-item clickable",
                                disabled: busy(),
                                onclick: {
                                    let uid = u.user_id.clone();
                                    move |_| start(uid.clone())
                                },
                                Avatar { seed: u.user_id.clone(), label: u.name.clone() }
                                div { class: "list-meta",
                                    strong { "{u.name}" }
                                    span { "{u.user_id}" }
                                }
                                Icon { name: "chat" }
                            }
                        }
                    }
                }
            }
        }
    }
}
