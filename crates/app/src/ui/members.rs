use dioxus::prelude::*;

use crate::{
    channels::Role,
    matrix,
    matrix::Mx,
    store::Store,
    ui::{
        icons::Icon,
        invite::InviteLinkCard,
        short_name,
        user::{UserAvatar, presence_label},
    },
};

#[component]
pub fn Members(room_id: String) -> Element {
    let mut store = use_context::<Store>();
    let mut invitee = use_signal(String::new);
    let mut confirm_leave = use_signal(|| false);
    let rid = room_id.clone();
    let mut members = use_resource(move || {
        let rid = rid.clone();
        async move {
            let room = matrix::room(&store.client(), &rid).ok()?;
            store.report(matrix::members(&room).await)
        }
    });
    let me = store
        .client
        .read()
        .as_ref()
        .and_then(|c| c.user_id().map(|u| u.to_string()))
        .unwrap_or_default();
    let my_power = members
        .read()
        .as_ref()
        .and_then(|m| {
            m.as_ref()?
                .iter()
                .find(|x| x.user_id == me)
                .map(|x| x.power)
        })
        .unwrap_or(0);
    let bot = store
        .api
        .read()
        .as_ref()
        .and_then(|a| a.service_user_id())
        .unwrap_or_default();
    let count = members
        .read()
        .as_ref()
        .and_then(|m| m.as_ref().map(|l| l.len()))
        .unwrap_or(0);

    let presence = store.presence.read().clone();
    // Prima chi è online, poi chi è assente, poi gli altri (come su Discord).
    let rank = |uid: &str| match presence.get(uid).map(|p| p.kind) {
        Some(matrix::PresenceKind::Online) => 0,
        Some(matrix::PresenceKind::Idle) => 1,
        _ => 2,
    };
    let sorted: Option<Vec<matrix::MemberInfo>> = members.read().clone().flatten().map(|mut l| {
        l.sort_by_key(|m| (m.user_id == bot, rank(&m.user_id)));
        l
    });
    let online = sorted
        .as_ref()
        .map(|l| {
            l.iter()
                .filter(|m| m.user_id != bot && rank(&m.user_id) < 2)
                .count()
        })
        .unwrap_or(0);
    let invite_rid = room_id.clone();
    let leave_rid = room_id.clone();
    // Canali della stanza: kick, uscita e ruoli valgono anche lì.
    let channels: Vec<String> = store
        .rooms
        .read()
        .iter()
        .find(|r| r.room_id == room_id)
        .map(|r| r.children.clone())
        .unwrap_or_default();
    let rooms_of = move |rid: &str, channels: &[String]| -> Vec<matrix_sdk::Room> {
        let client = store.client();
        std::iter::once(rid.to_string())
            .chain(channels.iter().cloned())
            .filter_map(|id| matrix::room(&client, &id).ok())
            .collect()
    };
    let can_roles = my_power >= shared::OWNER_POWER;

    rsx! {
        div { class: "page narrow",
            div { class: "page-head",
                div {
                    h2 { "Membri" span { class: "pill", "{count}" } }
                    if online > 0 { span { class: "pill success", "{online} online" } }
                    p { class: "muted",
                        if can_roles { "Chi fa parte della stanza e con quale ruolo. Come proprietario puoi cambiare i ruoli." }
                        else { "Chi fa parte della stanza e con quale ruolo." }
                    }
                }
            }
            if my_power >= shared::MEMBER_POWER { form { class: "inline-form",
                onsubmit: move |evt: FormEvent| {
                    evt.prevent_default();
                    let (rid, uid) = (invite_rid.clone(), invitee().trim().to_string());
                    spawn(async move {
                        if let Some(room) = store.report(matrix::room(&store.client(), &rid))
                            && store.report(matrix::invite(&room, &uid).await).is_some() {
                                invitee.set(String::new());
                                members.restart();
                            }
                    });
                },
                div { class: "input-icon grow",
                    Icon { name: "user-plus" }
                    input { class: "input", value: "{invitee}", placeholder: "@utente:server", oninput: move |e| invitee.set(e.value()) }
                }
                button { r#type: "submit", class: "btn primary", disabled: invitee().trim().is_empty(), "Invita" }
            } }
            div { class: "list-card",
                match sorted {
                    Some(list) => rsx! {
                        for m in list {
                            div { key: "{m.user_id}", class: "list-item",
                                UserAvatar { user_id: m.user_id.clone(), label: m.name.clone(), show_offline: m.user_id != bot }
                                div { class: "list-meta",
                                    oncontextmenu: {
                                        let uid = m.user_id.clone();
                                        move |e: MouseEvent| crate::ui::user::open_menu(store, &uid, &e)
                                    },
                                    strong {
                                        "{m.name}"
                                        if m.user_id == me { span { class: "muted", " (tu)" } }
                                    }
                                    span {
                                        if m.user_id != bot {
                                            "{presence_label(presence.get(&m.user_id))} · "
                                        }
                                        "{m.user_id}"
                                    }
                                }
                                if m.user_id == bot { span { class: "pill", "Servizio" } }
                                else if can_roles && m.user_id != me && m.power < my_power {
                                    select { class: "input sm role-select", title: "Ruolo di {short_name(&m.user_id)}",
                                        value: Role::of(m.power).key(),
                                        onchange: {
                                            let (uid, channels) = (m.user_id.clone(), channels.clone());
                                            let rid = room_id.clone();
                                            move |e: FormEvent| {
                                                let Some(role) = Role::from_key(&e.value()) else { return };
                                                let rooms = rooms_of(&rid, &channels);
                                                let uid = uid.clone();
                                                spawn(async move {
                                                    store.report(crate::channels::set_role(&rooms, &uid, role).await);
                                                    members.restart();
                                                });
                                            }
                                        },
                                        for r in Role::ALL {
                                            option { key: "{r.key()}", value: r.key(), selected: Role::of(m.power) == r, "{r.label()}" }
                                        }
                                    }
                                }
                                else {
                                    match Role::of(m.power) {
                                        Role::Owner => rsx! { span { class: "pill primary", "Proprietario" } },
                                        Role::Moderator => rsx! { span { class: "pill success", "Moderatore" } },
                                        Role::Guest => rsx! { span { class: "pill", "Ospite" } },
                                        Role::Member => rsx! {},
                                    }
                                }
                                if m.user_id != me && m.user_id != bot {
                                    button { class: "icon-btn ghost sm", title: "Messaggio diretto a {short_name(&m.user_id)}",
                                        onclick: {
                                            let uid = m.user_id.clone();
                                            move |_| { let uid = uid.clone(); async move { store.open_dm(&uid).await; } }
                                        },
                                        Icon { name: "chat" }
                                    }
                                }
                                if my_power >= 50 && m.user_id != me && m.power < my_power && m.user_id != bot {
                                    button { class: "icon-btn ghost sm danger-hover", title: "Rimuovi {short_name(&m.user_id)}",
                                        onclick: {
                                            let (rid, uid, channels) = (room_id.clone(), m.user_id.clone(), channels.clone());
                                            move |_| {
                                                let rooms = rooms_of(&rid, &channels);
                                                let uid = uid.clone();
                                                async move {
                                                    // Prima i canali: dalla stanza poi non si rientrerebbe più.
                                                    for room in rooms.iter().skip(1) {
                                                        store.report(matrix::kick(room, &uid).await);
                                                    }
                                                    if let Some(room) = rooms.first() {
                                                        store.report(matrix::kick(room, &uid).await);
                                                        members.restart();
                                                    }
                                                }
                                            }
                                        },
                                        Icon { name: "user-x" }
                                    }
                                }
                            }
                        }
                    },
                    _ => rsx! {
                        for i in 0..3 { div { key: "{i}", class: "skeleton-row", span { class: "skeleton circle" } span { class: "skeleton line" } } }
                    },
                }
            }
            InviteLinkCard { room_id: room_id.clone() }
            div { class: "callout danger",
                span { class: "callout-icon", Icon { name: "logout" } }
                div { class: "callout-body",
                    strong { "Esci dalla stanza" }
                    p { "Non riceverai più messaggi; per rientrare servirà un nuovo invito." }
                }
                if confirm_leave() {
                    div { class: "row",
                        button { class: "btn ghost", onclick: move |_| confirm_leave.set(false), "Annulla" }
                        button { class: "btn danger",
                            onclick: move |_| {
                                let rooms = rooms_of(&leave_rid, &channels);
                                async move {
                                    for room in rooms.iter().skip(1) {
                                        let _ = room.leave().await;
                                    }
                                    if let Some(room) = rooms.first()
                                        && store.report(room.leave().await.mx()).is_some() {
                                            store.selected.set(None);
                                        }
                                }
                            },
                            "Conferma uscita"
                        }
                    }
                } else {
                    button { class: "btn danger-outline", onclick: move |_| confirm_leave.set(true), "Esci" }
                }
            }
        }
    }
}
