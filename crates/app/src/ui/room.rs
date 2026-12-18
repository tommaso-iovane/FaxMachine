use dioxus::prelude::*;

use crate::{
    matrix,
    matrix::Mx,
    store::Store,
    ui::{
        board::Board,
        call::CallPanel,
        chat::Chat,
        files::Files,
        icons::{Avatar, Icon},
        members::Members,
    },
};

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Chat,
    Board,
    Files,
    Call,
    Members,
}

const TABS: [(Tab, &str, &str); 5] = [
    (Tab::Chat, "chat", "Chat"),
    (Tab::Board, "board", "Bacheca"),
    (Tab::Files, "folder", "File"),
    (Tab::Call, "video", "Chiamata"),
    (Tab::Members, "users", "Membri"),
];

/// Nei messaggi diretti, come su Discord, niente bacheca né gestione membri.
const DM_TABS: [(Tab, &str, &str); 3] = [
    (Tab::Chat, "chat", "Chat"),
    (Tab::Files, "folder", "File"),
    (Tab::Call, "video", "Chiamata"),
];

#[component]
pub fn RoomView(room_id: String) -> Element {
    let mut store = use_context::<Store>();
    let mut tab = use_signal(|| Tab::Chat);
    // «Torna alla chiamata» dal pannello della chiamata attiva.
    use_effect(move || {
        if (store.call_focus)() {
            tab.set(Tab::Call);
            store.call_focus.set(false);
        }
    });
    // Un risultato della ricerca apre il canale e la scheda giusti.
    let jump_rid = room_id.clone();
    use_effect(move || {
        let jump = store.jump.read().clone();
        let Some(j) = jump else { return };
        let is_child = store
            .rooms
            .peek()
            .iter()
            .any(|r| r.room_id == jump_rid && r.children.contains(&j.room_id));
        if j.room_id != jump_rid && !is_child {
            return;
        }
        if is_child {
            if store.channel.peek().get(&jump_rid) != Some(&j.room_id) {
                store
                    .channel
                    .write()
                    .insert(jump_rid.clone(), j.room_id.clone());
            }
        } else if store.channel.peek().contains_key(&jump_rid) {
            store.channel.write().remove(&jump_rid);
        }
        tab.set(match j.kind {
            crate::store::History::Chat => Tab::Chat,
            crate::store::History::Board => Tab::Board,
        });
    });
    // In chiamata qui o in uno dei canali vocali della stanza.
    let in_call = store.call.read().room_id.as_ref().is_some_and(|c| {
        *c == room_id
            || store
                .rooms
                .read()
                .iter()
                .any(|r| r.room_id == room_id && r.voice.contains(c))
    });
    let mut busy = use_signal(|| false);
    // Chiamata in avvio dal tasto «Chiama» dei messaggi diretti.
    let mut calling = use_signal(|| false);
    let info = store
        .rooms
        .read()
        .iter()
        .find(|r| r.room_id == room_id)
        .cloned();
    let Some(info) = info else {
        // Prima sync non ancora arrivata (es. riapertura dell'ultima stanza all'avvio).
        if store.rooms.read().is_empty() {
            return rsx! {
                div { class: "room room-skeleton", aria_busy: "true",
                    header { class: "room-head",
                        div { class: "room-title",
                            span { class: "skeleton sq" }
                            span { class: "skeleton line", style: "width: 9rem; height: 1rem" }
                        }
                    }
                    div { class: "room-body flush", div { class: "chat", div { class: "messages",
                        crate::ui::chat::ChatSkeleton {}
                    } } }
                }
            };
        }
        return rsx! {
            crate::ui::EmptyState { icon: "hash", title: "Stanza non disponibile",
                text: "Potresti non farne più parte, oppure la sincronizzazione è ancora in corso." }
        };
    };

    if info.invited {
        let rid = room_id.clone();
        return rsx! {
            div { class: "invite-wrap",
                div { class: "card invite",
                    Avatar { seed: info.room_id.clone(), label: info.name.clone(), size: "lg", square: true }
                    span { class: "pill primary", "Invito" }
                    h2 { "{info.name}" }
                    if let Some(t) = &info.topic { p { class: "muted", "{t}" } }
                    if info.dm.is_some() {
                        p { "Vuole avviare una conversazione diretta con te." }
                    } else {
                        p { "Sei stato invitato a unirti a questa stanza." }
                    }
                    div { class: "row center",
                        button { class: "btn", disabled: busy(), onclick: {
                            let rid = rid.clone();
                            move |_| { let rid = rid.clone(); async move {
                                busy.set(true);
                                if let Some(room) = store.report(matrix::room(&store.client(), &rid)) {
                                    store.report(room.leave().await.mx());
                                    store.selected.set(None);
                                }
                                busy.set(false);
                            }}
                        }, "Rifiuta" }
                        button { class: "btn primary", disabled: busy(), onclick: move |_| { let rid = rid.clone(); async move {
                            busy.set(true);
                            if let Some(room) = store.report(matrix::room(&store.client(), &rid)) {
                                store.report(room.join().await.mx());
                            }
                            busy.set(false);
                        }},
                            Icon { name: "check" } "Accetta invito"
                        }
                    }
                }
            }
        };
    }

    let current = tab();
    let is_dm = info.dm.is_some();
    let tabs: &[(Tab, &str, &str)] = if is_dm { &DM_TABS } else { &TABS };
    // Canale aperto: chat e bacheca sono sue. Un canale eliminato riporta a General.
    let channel = Some(store.open_channel(&room_id))
        .filter(|c| info.children.contains(c) && !info.voice.contains(c))
        .unwrap_or_else(|| room_id.clone());
    // Canale vocale della scheda «Chiamata» («General» = la chiamata della stanza).
    let voice = Some(store.open_voice(&room_id))
        .filter(|c| info.voice.contains(c))
        .unwrap_or_else(|| room_id.clone());
    let name_of = |id: &str| {
        if id == room_id {
            crate::channels::GENERAL.to_string()
        } else {
            store
                .rooms
                .read()
                .iter()
                .find(|r| r.room_id == id)
                .map(|r| r.name.clone())
                .unwrap_or_default()
        }
    };
    // Nella scheda «Chiamata» l'intestazione mostra il canale vocale, altrove il testuale.
    let channel_name = if current == Tab::Call {
        format!("🔊 {}", name_of(&voice))
    } else {
        format!("# {}", name_of(&channel))
    };
    let board_unread = if info.dm.is_none() {
        store.board_unread(&channel)
    } else {
        0
    };
    let (seed, square, subtitle) = match &info.dm {
        Some(uid) => (uid.clone(), false, Some(uid.clone())),
        None => (
            info.room_id.clone(),
            true,
            Some(match &info.topic {
                Some(t) => format!("{channel_name} · {t}"),
                None => channel_name,
            }),
        ),
    };
    rsx! {
        div { class: "room",
            header { class: "room-head",
                div { class: "room-title",
                    Avatar { seed, label: info.name.clone(), square }
                    div { class: "room-title-text",
                        h2 { "{info.name}" }
                        if let Some(t) = subtitle { p { "{t}" } }
                    }
                }
                div { class: "room-head-actions",
                button { r#type: "button", class: "icon-btn ghost", title: "Cerca messaggi e post",
                    onclick: {
                        let rid = room_id.clone();
                        move |_| store.search.set(Some(crate::ui::search::SearchOpen { room_id: Some(rid.clone()) }))
                    },
                    Icon { name: "search" }
                }
                nav { class: "segmented", role: "tablist",
                    for &(t, icon, label) in tabs {
                        // Nei messaggi diretti la scheda «Chiamata» è un tasto che chiama
                        // subito, senza passare dalla lobby.
                        {let dm_call = is_dm && t == Tab::Call && !in_call;
                        let label = if dm_call { "Chiama" } else { label };
                        let rid = room_id.clone();
                        rsx! {
                        button {
                            key: "{icon}",
                            role: "tab",
                            class: if current == t { "seg active" } else if dm_call { "seg call" } else { "seg" },
                            title: "{label}",
                            disabled: dm_call && calling(),
                            onclick: move |_| {
                                if !dm_call {
                                    tab.set(t);
                                    return;
                                }
                                let rid = rid.clone();
                                calling.set(true);
                                spawn(async move {
                                    match crate::ui::call::join_with_prefs(store, rid).await {
                                        Ok(()) => tab.set(Tab::Call),
                                        Err(e) => store.set_error(format!("Impossibile avviare la chiamata: {e:#}")),
                                    }
                                    calling.set(false);
                                });
                            },
                            Icon { name: icon }
                            span { class: "seg-label", "{label}" }
                            if t == Tab::Call && in_call { span { class: "dot", title: "Sei in questa chiamata" } }
                            if t == Tab::Board && board_unread > 0 && current != Tab::Board {
                                span { class: "dot", title: "Post non letti" }
                            }
                        }
                        }}
                    }
                }
                }
            }
            div { class: if current == Tab::Chat || current == Tab::Call { "room-body flush" } else { "room-body" },
                match current {
                    Tab::Chat => rsx! { Chat { key: "{channel}", room_id: channel.clone() } },
                    Tab::Board => rsx! { Board { key: "{channel}", room_id: channel.clone() } },
                    Tab::Files => rsx! { Files { room_id: room_id.clone() } },
                    Tab::Call => rsx! { CallPanel { key: "{voice}", room_id: voice.clone() } },
                    Tab::Members => rsx! { Members { room_id: room_id.clone() } },
                }
            }
        }
    }
}
