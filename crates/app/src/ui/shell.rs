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
    // Aprendo una stanza (o un canale) i suoi DM e menzioni non letti si azzerano.
    use_effect(move || {
        let selected = store.selected.read().clone();
        if *store.view.read() == View::Rooms
            && let Some(rid) = selected
        {
            let open = store.open_channel(&rid);
            for id in [rid, open] {
                if store.unread.peek().contains_key(&id) {
                    store.unread.write().remove(&id);
                }
            }
        }
    });
    // Un canale selezionato direttamente (ricerca, notifica, ultimo aperto) si apre
    // dentro la sua stanza.
    use_effect(move || {
        let selected = store.selected.read().clone();
        let Some(sel) = selected else { return };
        let parent = {
            let rooms = store.rooms.read();
            rooms
                .iter()
                .find(|r| r.room_id == sel)
                .and_then(|r| r.parent.as_ref())
                .and_then(|p| {
                    rooms
                        .iter()
                        .find(|r| &r.room_id == p && r.children.contains(&sel))
                })
                .map(|p| (p.room_id.clone(), p.voice.contains(&sel)))
        };
        if let Some((p, voice)) = parent {
            if voice {
                store.voice.write().insert(p.clone(), sel);
                store.call_focus.set(true);
            } else {
                store.channel.write().insert(p.clone(), sel);
            }
            store.selected.set(Some(p));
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
    // I canali stanno sotto la loro stanza, non nell'elenco (anche da invitati, in attesa
    // dell'ingresso automatico).
    let channel_ids: std::collections::HashSet<String> = {
        let rooms = store.rooms.read();
        rooms
            .iter()
            .flat_map(|r| r.children.iter().cloned())
            .chain(rooms.iter().filter_map(|r| {
                r.parent
                    .as_ref()
                    .filter(|p| rooms.iter().any(|x| &x.room_id == *p))
                    .map(|_| r.room_id.clone())
            }))
            .collect()
    };
    let matching: Vec<_> = store
        .rooms
        .read()
        .iter()
        .filter(|r| !channel_ids.contains(&r.room_id))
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
    let archived_unread: u32 = archived.iter().map(|r| store.room_unread(r)).sum();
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
                                    unread: store.room_unread(&r), room: r, on_select: move |_| sidebar_open.set(false) }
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
                                unread: store.room_unread(&r), room: r, on_select: move |_| sidebar_open.set(false) }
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
                                unread: store.room_unread(&r), room: r, on_select: move |_| sidebar_open.set(false) }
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
                                        unread: store.room_unread(&r), room: r, on_select: move |_| sidebar_open.set(false) }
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
            crate::ui::chat::ImageContextMenu {}
            crate::ui::user::UserMenu {}
            RoomMenu {}
            JoinVoiceDialog {}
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
    unread: u32,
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
            div { class: "room-row",
            button {
                class,
                title: room.dm.clone().unwrap_or_default(),
                oncontextmenu: {
                    let (dm, rid, invited) = (room.dm.clone(), room.room_id.clone(), room.invited);
                    move |e: MouseEvent| match &dm {
                        Some(d) => crate::ui::user::open_menu(store, d, &e),
                        None if !invited => open_room_menu(store, &rid, false, &e),
                        None => {}
                    }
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
                if unread > 0 {
                    span { class: "badge", title: if room.dm.is_some() { "Messaggi non letti" } else { "Post e menzioni non letti" }, "{unread}" }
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
            if active && room.dm.is_none() && !room.invited {
                ChannelList { room: room.clone(), on_select }
            }
        }
    }
}

/// Canali della stanza aperta, sotto la sua voce (come la colonna dei canali di Discord):
/// i testuali («General», cioè la stanza stessa, e poi gli altri in ordine alfabetico) e i
/// vocali, con chi è collegato.
#[component]
fn ChannelList(room: matrix::RoomInfo, on_select: EventHandler<()>) -> Element {
    let mut store = use_context::<Store>();
    // Dialogo «Nuovo canale» aperto: `Some(true)` per un canale vocale.
    let mut creating = use_signal(|| None::<bool>);
    let mut voice_users = use_signal(std::collections::HashMap::<String, Vec<String>>::new);
    // Chi è nei canali vocali della stanza: aggiornato ogni 8 secondi finché è aperta.
    let poll_rid = room.room_id.clone();
    use_future(move || {
        let rid = poll_rid.clone();
        async move {
            loop {
                let ids: Vec<String> = std::iter::once(rid.clone())
                    .chain(
                        store
                            .rooms
                            .peek()
                            .iter()
                            .find(|r| r.room_id == rid)
                            .map(|r| r.voice.clone())
                            .unwrap_or_default(),
                    )
                    .collect();
                let api = store.api.peek().clone();
                if let Some(api) = api {
                    let mut found = std::collections::HashMap::new();
                    for id in ids {
                        if let Ok(users) = api.call_participants(&id).await
                            && !users.is_empty()
                        {
                            found.insert(id, users);
                        }
                    }
                    if *voice_users.peek() != found {
                        voice_users.set(found);
                    }
                }
                matrix_sdk::sleep::sleep(std::time::Duration::from_secs(8)).await;
            }
        }
    });

    let open = store.open_channel(&room.room_id);
    let parent = room.room_id.clone();
    let names = |ids: &[String]| -> Vec<(String, String)> {
        let rooms = store.rooms.read();
        let mut v: Vec<(String, String)> = ids
            .iter()
            .filter_map(|c| {
                rooms
                    .iter()
                    .find(|r| &r.room_id == c && !r.invited)
                    .map(|r| (c.clone(), r.name.clone()))
            })
            .collect();
        v.sort_by_key(|(_, n)| n.to_lowercase());
        v
    };
    let text_ids: Vec<String> = room
        .children
        .iter()
        .filter(|c| !room.voice.contains(c))
        .cloned()
        .collect();
    let mut texts = names(&text_ids);
    texts.insert(0, (parent.clone(), crate::channels::GENERAL.to_string()));
    let mut voices = names(&room.voice);
    voices.insert(0, (parent.clone(), crate::channels::GENERAL.to_string()));

    // Nella chiamata in corso i partecipanti si vedono subito, con microfono e voce.
    let call = store.call.read().clone();
    let live: Vec<(String, String, bool, bool)> = {
        let mut seen = std::collections::HashSet::new();
        call.media
            .participants
            .iter()
            .filter(|p| seen.insert(p.user.clone()))
            .map(|p| (p.user.clone(), p.name.clone(), p.mic, p.speaking))
            .collect()
    };
    let users_of = |id: &str| -> Vec<(String, String, bool, bool)> {
        if call.is_in(id) && !call.connecting {
            return live.clone();
        }
        voice_users
            .read()
            .get(id)
            .map(|u| {
                u.iter()
                    .map(|uid| (uid.clone(), crate::ui::short_name(uid), true, false))
                    .collect()
            })
            .unwrap_or_default()
    };
    let can = room.can_channels;
    rsx! {
        div { class: "channel-section",
            div { class: "channel-label",
                span { "Canali testuali" }
                if can {
                    button { r#type: "button", class: "icon-btn ghost xs", title: "Nuovo canale testuale",
                        onclick: move |_| creating.set(Some(false)), Icon { name: "plus" } }
                }
            }
            ul { class: "channel-list", role: "list",
                for (id, name) in texts {
                    {
                        let unread = store.channel_unread(&id);
                        let general = id == parent;
                        let mut class = String::from("channel-item");
                        if open == id { class.push_str(" active"); }
                        if unread > 0 { class.push_str(" unread"); }
                        rsx! {
                            li { key: "{id}",
                                button { r#type: "button", class,
                                    onclick: {
                                        let (id, parent) = (id.clone(), parent.clone());
                                        move |_| {
                                            if general {
                                                store.channel.write().remove(&parent);
                                            } else {
                                                store.channel.write().insert(parent.clone(), id.clone());
                                            }
                                            store.selected.set(Some(parent.clone()));
                                            store.view.set(View::Rooms);
                                            on_select.call(());
                                        }
                                    },
                                    oncontextmenu: {
                                        let id = id.clone();
                                        move |e: MouseEvent| open_room_menu(store, &id, general, &e)
                                    },
                                    Icon { name: "hash" }
                                    span { class: "nav-text", "{name}" }
                                    if unread > 0 { span { class: "badge", title: "Post e menzioni non letti", "{unread}" } }
                                }
                            }
                        }
                    }
                }
            }
            div { class: "channel-label",
                span { "Canali vocali" }
                if can {
                    button { r#type: "button", class: "icon-btn ghost xs", title: "Nuovo canale vocale",
                        onclick: move |_| creating.set(Some(true)), Icon { name: "plus" } }
                }
            }
            ul { class: "channel-list", role: "list",
                for (id, name) in voices {
                    {
                        let general = id == parent;
                        let here = call.is_in(&id);
                        let users = users_of(&id);
                        let class = if here { "channel-item voice active" } else { "channel-item voice" };
                        let title = if here { "Torna alla chiamata" } else { "Entra nel canale vocale" };
                        rsx! {
                            li { key: "v-{id}",
                                button { r#type: "button", class, title,
                                    onclick: {
                                        let (id, parent) = (id.clone(), parent.clone());
                                        move |_| {
                                            on_select.call(());
                                            let (id, parent) = (id.clone(), parent.clone());
                                            open_voice(store, &parent, &id);
                                            // Si entra solo dopo la conferma (intanto si vede l'anteprima).
                                            if !store.call.peek().is_in(&id) {
                                                store.voice_join.set(Some(id));
                                            }
                                        }
                                    },
                                    oncontextmenu: {
                                        let id = id.clone();
                                        move |e: MouseEvent| open_room_menu(store, &id, general, &e)
                                    },
                                    Icon { name: "volume" }
                                    span { class: "nav-text", "{name}" }
                                    if !users.is_empty() { span { class: "voice-count", title: "Persone collegate", "{users.len()}" } }
                                }
                                if !users.is_empty() {
                                    ul { class: "voice-users",
                                        for (uid, uname, mic, speaking) in users {
                                            li { key: "{uid}", class: if speaking { "voice-user speaking" } else { "voice-user" },
                                                oncontextmenu: {
                                                    let uid = uid.clone();
                                                    move |e: MouseEvent| crate::ui::user::open_menu(store, &uid, &e)
                                                },
                                                crate::ui::user::UserAvatar { user_id: uid.clone(), label: uname.clone(), size: "sm", interactive: false }
                                                span { class: "nav-text", "{uname}" }
                                                if !mic { span { class: "voice-muted", title: "Microfono spento", Icon { name: "mic-off" } } }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        if let Some(voice) = creating() {
            CreateChannelDialog { parent: room.room_id.clone(), voice, on_close: move |_| creating.set(None) }
        }
    }
}

/// Mostra nella scheda «Chiamata» della stanza `parent` il canale vocale `id` (la stanza
/// stessa per «General») e la apre.
pub fn open_voice(mut store: Store, parent: &str, id: &str) {
    if id == parent {
        if store.voice.peek().contains_key(parent) {
            store.voice.write().remove(parent);
        }
    } else {
        store
            .voice
            .write()
            .insert(parent.to_string(), id.to_string());
    }
    store.selected.set(Some(parent.to_string()));
    store.view.set(View::Rooms);
    store.call_focus.set(true);
}

fn channel_icon(voice: bool) -> &'static str {
    if voice { "volume" } else { "hash" }
}

/// Dove aprire il menu contestuale di una stanza o di un canale.
#[derive(Clone, Debug, PartialEq)]
pub struct RoomMenuAt {
    pub room_id: String,
    /// Voce «General»: riguarda solo la stanza, non i suoi canali.
    pub general: bool,
    pub x: f64,
    pub y: f64,
}

fn open_room_menu(mut store: Store, room_id: &str, general: bool, e: &MouseEvent) {
    e.prevent_default();
    e.stop_propagation();
    let p = e.client_coordinates();
    store.room_menu.set(Some(RoomMenuAt {
        room_id: room_id.to_string(),
        general,
        x: p.x,
        y: p.y,
    }));
}

/// Menu contestuale di stanze e canali: «Segna come letto» e, per i moderatori,
/// «Elimina canale».
#[component]
fn RoomMenu() -> Element {
    let mut store = use_context::<Store>();
    let mut confirm = use_signal(|| false);
    let Some(at) = store.room_menu.read().clone() else {
        return rsx! {};
    };
    let (info, parent) = {
        let rooms = store.rooms.read();
        let info = rooms.iter().find(|r| r.room_id == at.room_id).cloned();
        let parent = info
            .as_ref()
            .and_then(|i| i.parent.as_ref())
            .and_then(|p| {
                rooms
                    .iter()
                    .find(|r| &r.room_id == p && r.children.contains(&at.room_id))
            })
            .cloned();
        (info, parent)
    };
    let Some(info) = info else {
        return rsx! {};
    };
    let mut close = move || {
        confirm.set(false);
        store.room_menu.set(None);
    };
    let is_channel = parent.is_some();
    let title = if at.general {
        crate::channels::GENERAL.to_string()
    } else if is_channel {
        let voice = parent
            .as_ref()
            .is_some_and(|p| p.voice.contains(&info.room_id));
        format!("{} {}", if voice { "🔊" } else { "#" }, info.name)
    } else {
        info.name.clone()
    };
    let unread = if at.general || is_channel {
        store.channel_unread(&info.room_id)
    } else {
        store.room_unread(&info)
    };
    let can_delete = parent.as_ref().is_some_and(|p| p.can_channels);
    let style = format!(
        "left: min({}px, calc(100vw - 15rem)); top: max(.5rem, min({}px, calc(100vh - 10rem)));",
        at.x, at.y
    );
    let rid = info.room_id.clone();
    let general = at.general;
    rsx! {
        div { class: "menu-backdrop",
            onclick: move |_| close(),
            oncontextmenu: move |e| { e.prevent_default(); close(); },
        }
        div { class: "context-menu", role: "menu", style: "{style}",
            onkeydown: move |e: KeyboardEvent| if e.key() == Key::Escape { close() },
            div { class: "context-menu-head",
                div { class: "list-meta",
                    strong { "{title}" }
                    span { if unread > 0 { "{unread} non letti" } else { "Tutto letto" } }
                }
            }
            button { r#type: "button", class: "menu-item", role: "menuitem",
                onmounted: move |e| async move { let _ = e.set_focus(true).await; },
                onclick: {
                    let rid = rid.clone();
                    move |_| { close(); store.mark_read(&rid, !general); }
                },
                Icon { name: "check" } "Segna come letto"
            }
            if can_delete && let Some(p) = parent.clone() {
                button { r#type: "button", class: "menu-item danger", role: "menuitem",
                    onclick: {
                        let rid = rid.clone();
                        move |_| {
                            if !confirm() { confirm.set(true); return; }
                            close();
                            let (rid, pid) = (rid.clone(), p.room_id.clone());
                            if store.channel.peek().get(&pid) == Some(&rid) {
                                store.channel.write().remove(&pid);
                            }
                            dioxus::core::spawn_forever(async move {
                                if let Some(room) = store.report(matrix::room(&store.client(), &pid)) {
                                    store.report(crate::channels::unlink_channel(&room, &rid).await);
                                }
                            });
                        }
                    },
                    Icon { name: "trash" }
                    if confirm() { "Conferma eliminazione" } else { "Elimina canale" }
                }
            }
        }
    }
}

/// Conferma prima di entrare in un canale vocale ([`Store::voice_join`]). Montato nella
/// radice della shell: dentro la barra laterale (trasformata su mobile) resterebbe chiuso lì.
#[component]
fn JoinVoiceDialog() -> Element {
    let mut store = use_context::<Store>();
    let Some(id) = store.voice_join.read().clone() else {
        return rsx! {};
    };
    let name = store
        .rooms
        .read()
        .iter()
        .find(|r| r.room_id == id)
        .map(|r| r.name.clone())
        .unwrap_or_else(|| "canale vocale".into());
    // Già in un'altra chiamata: entrando la si lascia.
    let other = {
        let call = store.call.read();
        call.room_id.is_some() && !call.is_in(&id)
    };
    let mut close = move || store.voice_join.set(None);
    let join = move |evt: FormEvent| {
        evt.prevent_default();
        close();
        let id = id.clone();
        // Il dialogo si smonta chiudendosi: il task non deve dipendere da lui.
        dioxus::core::spawn_forever(async move {
            let res = crate::ui::call::join_with_prefs(store, id).await;
            store.report(res);
        });
    };
    rsx! {
        div { class: "modal-backdrop", onclick: move |_| close(),
            form { class: "modal confirm-modal", role: "dialog", aria_label: "Entra nel canale vocale",
                onclick: move |e| e.stop_propagation(),
                onkeydown: move |e: KeyboardEvent| if e.key() == Key::Escape { close() },
                onsubmit: join,
                div { class: "modal-head",
                    div {
                        h2 { "Entrare in 🔊 {name}?" }
                        p { class: "muted",
                            if other { "Lascerai la chiamata in corso." } else { "Gli altri ti sentiranno appena entri." }
                        }
                    }
                    button { r#type: "button", class: "icon-btn ghost sm", title: "Chiudi",
                        onclick: move |_| close(), Icon { name: "x" } }
                }
                div { class: "modal-foot",
                    button { r#type: "button", class: "btn", onclick: move |_| close(), "Annulla" }
                    button { r#type: "submit", class: "btn primary",
                        onmounted: move |e| async move { let _ = e.set_focus(true).await; },
                        Icon { name: "volume" } "Entra"
                    }
                }
            }
        }
    }
}

/// Crea un canale nella stanza: il backend crea la stanza Matrix, il client la collega
/// alla stanza (`m.space.child`), ci entra e la apre.
#[component]
fn CreateChannelDialog(parent: String, voice: bool, on_close: EventHandler<()>) -> Element {
    let mut store = use_context::<Store>();
    let mut name = use_signal(String::new);
    let mut voice = use_signal(move || voice);
    let mut busy = use_signal(|| false);
    let submit = move |evt: FormEvent| {
        evt.prevent_default();
        let parent = parent.clone();
        let n = name().trim().to_string();
        if n.is_empty() {
            return;
        }
        busy.set(true);
        let is_voice = voice();
        spawn(async move {
            let res: anyhow::Result<String> = async {
                let client = store.client();
                let id = store.api().create_channel(&parent, &n).await?;
                let room = matrix::room(&client, &parent)?;
                crate::channels::link_channel(&room, &id, is_voice).await?;
                crate::channels::join_channel(&client, &id).await?;
                Ok(id)
            }
            .await;
            if let Some(id) = store.report(res) {
                if is_voice {
                    // Come su Discord, il canale vocale appena creato non fa entrare in
                    // chiamata: se ne apre l'anteprima.
                    open_voice(store, &parent, &id);
                } else {
                    store.channel.write().insert(parent.clone(), id);
                    store.selected.set(Some(parent.clone()));
                    store.view.set(View::Rooms);
                }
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
                        h2 { "Nuovo canale" }
                        p { class: "muted", "File e membri restano della stanza." }
                    }
                    button { r#type: "button", class: "icon-btn ghost sm", title: "Chiudi",
                        onclick: move |_| on_close.call(()), Icon { name: "x" } }
                }
                div { class: "modal-body",
                    div { class: "field", role: "radiogroup", aria_label: "Tipo di canale",
                        label { "Tipo di canale" }
                        button { r#type: "button", class: if voice() { "kind-option" } else { "kind-option active" },
                            role: "radio", aria_checked: !voice(), onclick: move |_| voice.set(false),
                            Icon { name: "hash" }
                            span { class: "kind-text",
                                strong { "Testuale" }
                                span { class: "muted", "Chat e bacheca, per messaggi, post e allegati." }
                            }
                        }
                        button { r#type: "button", class: if voice() { "kind-option active" } else { "kind-option" },
                            role: "radio", aria_checked: voice(), onclick: move |_| voice.set(true),
                            Icon { name: "volume" }
                            span { class: "kind-text",
                                strong { "Vocale" }
                                span { class: "muted", "Chiamata con voce, video e condivisione schermo." }
                            }
                        }
                    }
                    div { class: "field",
                        label { r#for: "cn", "Nome del canale" }
                        div { class: "input-icon",
                            Icon { name: channel_icon(voice()) }
                            input { id: "cn", class: "input", value: "{name}", required: true, maxlength: 80,
                                autofocus: true, placeholder: "es. annunci",
                                oninput: move |e| name.set(e.value()) }
                        }
                    }
                }
                div { class: "modal-foot",
                    button { r#type: "button", class: "btn", onclick: move |_| on_close.call(()), "Annulla" }
                    button { r#type: "submit", class: "btn primary", disabled: busy() || name().trim().is_empty(),
                        if busy() { Icon { name: "loader", class: "spin" } "Creazione…" } else { "Crea canale" }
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
