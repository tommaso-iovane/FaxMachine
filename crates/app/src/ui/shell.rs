use dioxus::prelude::*;

use crate::{
    matrix,
    store::{Store, View},
    ui::{
        EmptyState,
        admin::AdminPanel,
        call::{CallDock, CallNoticeToast, CallPill, IncomingCallBanner},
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
    let mut archive_open = use_signal(|| false);
    let mut dark = store.dark;
    // Scorciatoie da tastiera della chiamata, attive in tutta l'app.
    use_hook(move || {
        spawn(crate::ui::call::listen_shortcuts(store));
        spawn(crate::ui::call::listen_tile_menu(store));
        spawn(crate::ui::call::watch_camera(store));
    });
    use_effect(move || {
        crate::ui::call::sync_in_call_flag(store.call.read().room_id.is_some());
    });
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
    let matching: Vec<_> = store
        .rooms
        .read()
        .iter()
        .filter(|r| q.is_empty() || r.name.to_lowercase().contains(&q))
        .cloned()
        .collect();
    // Archiviate in fondo (chiuse), fissate in cima; il resto diviso tra stanze e DM.
    let (archived, active): (Vec<_>, Vec<_>) =
        matching.into_iter().partition(|r| r.archived && !r.invited);
    let (pinned, others): (Vec<_>, Vec<_>) =
        active.into_iter().partition(|r| r.pinned && !r.invited);
    let (dms, rooms): (Vec<_>, Vec<_>) = others.into_iter().partition(|r| r.dm.is_some());
    let invites = rooms.iter().filter(|r| r.invited).count();
    let selected = store.selected.read().clone();
    let view = *store.view.read();
    let unread = store.unread.read().clone();
    let archived_unread: u32 = archived.iter().filter_map(|r| unread.get(&r.room_id)).sum();
    // Cercando, le archiviate che corrispondono si vedono subito; così anche se quella
    // aperta è archiviata.
    let show_archived = archive_open()
        || !q.is_empty()
        || archived
            .iter()
            .any(|r| selected.as_deref() == Some(r.room_id.as_str()));
    let archive_chevron: &'static str = if show_archived {
        "chevron-down"
    } else {
        "chevron-right"
    };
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
                div { class: "sidebar-scroll",
                    if !pinned.is_empty() {
                        div { class: "nav-label",
                            span { "Fissate" }
                        }
                        ul { class: "room-list",
                            for r in pinned {
                                RoomItem { key: "{r.room_id}", active: view == View::Rooms && selected.as_deref() == Some(r.room_id.as_str()),
                                    unread: unread.get(&r.room_id).copied(), room: r, on_select: move |_| sidebar_open.set(false) }
                            }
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
                            RoomItem { key: "{r.room_id}", active: view == View::Rooms && selected.as_deref() == Some(r.room_id.as_str()),
                                unread: unread.get(&r.room_id).copied(), room: r, on_select: move |_| sidebar_open.set(false) }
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
                            RoomItem { key: "{r.room_id}", active: view == View::Rooms && selected.as_deref() == Some(r.room_id.as_str()),
                                unread: unread.get(&r.room_id).copied(), room: r, on_select: move |_| sidebar_open.set(false) }
                        }
                    }
                    if !archived.is_empty() {
                        button { r#type: "button", class: "nav-label archive-toggle",
                            "aria-expanded": show_archived,
                            onclick: move |_| archive_open.set(!archive_open()),
                            span { "Archiviate ({archived.len()})" }
                            if archived_unread > 0 { span { class: "badge", title: "Messaggi non letti", "{archived_unread}" } }
                            Icon { name: archive_chevron }
                        }
                        if show_archived {
                            ul { class: "room-list archived",
                                for r in archived {
                                    RoomItem { key: "{r.room_id}", active: view == View::Rooms && selected.as_deref() == Some(r.room_id.as_str()),
                                        unread: unread.get(&r.room_id).copied(), room: r, on_select: move |_| sidebar_open.set(false) }
                                }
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
            CallNoticeToast {}
            crate::ui::chat::ImageViewer {}
            crate::ui::user::UserMenu {}
            crate::ui::user::ProfileDialog {}
            crate::ui::invite::PendingInviteDialog {}
            crate::ui::search::SearchPanel {}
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

/// Voce della barra laterale (stanza o messaggio diretto) con le azioni «fissa in alto»
/// e «archivia» al passaggio del mouse.
#[component]
fn RoomItem(
    room: matrix::RoomInfo,
    active: bool,
    unread: Option<u32>,
    on_select: EventHandler<()>,
) -> Element {
    let mut store = use_context::<Store>();
    let id = room.room_id.clone();
    let set_flag = move |pinned: Option<bool>, archived: Option<bool>| {
        let id = id.clone();
        // Subito nella barra laterale; il tag arriva poi anche con la sync.
        if let Some(r) = store.rooms.write().iter_mut().find(|r| r.room_id == id) {
            if let Some(p) = pinned {
                r.pinned = p;
            }
            if let Some(a) = archived {
                r.archived = a;
            }
        }
        // `spawn_forever`: l'aggiornamento sposta la voce in un'altra sezione, e il
        // componente smontato cancellerebbe un normale `spawn` prima della richiesta.
        dioxus::core::spawn_forever(async move {
            let Some(room) = store.report(matrix::room(&store.client(), &id)) else {
                return;
            };
            store.report(matrix::set_room_flag(&room, pinned, archived).await);
        });
    };
    let (mut pin, mut archive) = (set_flag.clone(), set_flag);
    let (pinned, archived) = (room.pinned, room.archived);
    let pin_title = if pinned {
        "Togli dalle fissate"
    } else {
        "Fissa in alto"
    };
    let archive_title = if archived {
        "Togli dall'archivio"
    } else {
        "Archivia"
    };
    let id = room.room_id.clone();
    let class = if active {
        "nav-item active"
    } else {
        "nav-item"
    };
    rsx! {
        li { class: "room-item",
            button {
                class,
                title: room.dm.clone().unwrap_or_default(),
                oncontextmenu: {
                    let dm = room.dm.clone();
                    move |e: MouseEvent| if let Some(d) = &dm { crate::ui::user::open_menu(store, d, &e) }
                },
                onclick: move |_| {
                    store.selected.set(Some(id.clone()));
                    store.view.set(View::Rooms);
                    on_select.call(());
                },
                if let Some(partner) = &room.dm {
                    crate::ui::user::UserAvatar { user_id: partner.clone(), label: room.name.clone(), size: "sm", interactive: false, show_offline: true }
                } else {
                    Avatar { seed: room.room_id.clone(), label: room.name.clone(), size: "sm", square: true }
                }
                span { class: "nav-text", "{room.name}" }
                if let Some(n) = unread {
                    span { class: "badge", title: if room.dm.is_some() { "Messaggi non letti" } else { "Menzioni non lette" }, "{n}" }
                }
                if room.invited {
                    span { class: "dot", title: if room.dm.is_some() { "Nuova conversazione" } else { "Invito in attesa" } }
                }
            }
            if !room.invited {
                div { class: "room-actions",
                    button { r#type: "button", class: if pinned { "icon-btn ghost xs on" } else { "icon-btn ghost xs" }, title: pin_title,
                        onclick: move |e| {
                            e.stop_propagation();
                            // Fissare una conversazione archiviata la riporta tra le attive.
                            let unarchive = (!pinned && archived).then_some(false);
                            pin(Some(!pinned), unarchive);
                        },
                        Icon { name: "pin" }
                    }
                    button { r#type: "button", class: "icon-btn ghost xs", title: archive_title,
                        onclick: move |e| {
                            e.stop_propagation();
                            // Archiviando si toglie anche dalle fissate.
                            let unpin = (!archived && pinned).then_some(false);
                            archive(unpin, Some(!archived));
                        },
                        Icon { name: "archive" }
                    }
                }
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
    let mut invite_link = use_signal(String::new);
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
                        label { r#for: "rl", "Hai un link d'invito?" }
                        div { class: "input-with-btn",
                            input { id: "rl", class: "input", value: "{invite_link}", placeholder: "Incolla il link per entrare in una stanza esistente",
                                oninput: move |e| invite_link.set(e.value()) }
                            button { r#type: "button", class: "btn", disabled: crate::ui::invite::token_from(&invite_link()).is_none(),
                                onclick: move |_| {
                                    if let Some(t) = crate::ui::invite::token_from(&invite_link()) {
                                        store.pending_invite.set(Some(t));
                                        on_close.call(());
                                    }
                                },
                                "Apri"
                            }
                        }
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
