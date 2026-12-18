//! Avvisi in app: suoneria delle chiamate in arrivo e suono dei messaggi nuovi.
//!
//! Il suono e le notifiche di sistema li gestisce `assets/sounds.js` (`window.faxSound`),
//! con le preferenze dell'utente. Qui si decide *quando* avvisare: solo per eventi freschi
//! arrivati con la sync, mai per la cronologia, e mai per ciò che l'utente sta già guardando.
use dioxus::{core::spawn_forever, prelude::*};

use crate::{
    matrix::{CallNotify, ItemKind, TimelineItem},
    net::now_ms,
    store::{Store, View},
    ui::short_name,
};

/// Un evento più vecchio di così (rispetto all'orologio locale) non suona: arriva da una
/// sync dopo un periodo offline, o dalla prima sync dopo l'accesso.
const FRESH_MS: u64 = 60_000;

/// Chiamata in arrivo mostrata nel banner globale.
#[derive(Clone, Debug, PartialEq)]
pub struct IncomingCall {
    pub notify: CallNotify,
    pub caller: String,
    pub room_name: String,
    pub dm: bool,
    /// Invito personale dal pannello della chiamata.
    pub invited: bool,
}

fn js_str(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

fn sound(code: String) {
    document::eval(&format!("window.faxSound && window.faxSound.{code}"));
}

pub fn stop_ring() {
    sound("stopRing()".into());
}

fn me(store: &Store) -> Option<String> {
    store
        .client
        .peek()
        .as_ref()
        .and_then(|c| c.user_id().map(|u| u.to_string()))
}

/// Nome visualizzato di un membro (dallo store locale), altrimenti il localpart.
async fn member_name(store: Store, room_id: &str, user_id: &str) -> String {
    let Some(client) = store.client.peek().clone() else {
        return short_name(user_id);
    };
    if let (Ok(room), Ok(uid)) = (
        crate::matrix::room(&client, room_id),
        matrix_sdk::ruma::UserId::parse(user_id),
    ) && let Ok(Some(m)) = room.get_member_no_sync(&uid).await
        && let Some(n) = m.display_name()
    {
        return n.to_string();
    }
    short_name(user_id)
}

/// Un messaggio nuovo arrivato con la sync: suona se è di un altro, recente, e non è nella
/// stanza che l'utente ha davanti (`sounds.js` controlla anche se la finestra è visibile).
pub fn on_message(store: Store, item: &TimelineItem) {
    let ItemKind::Message {
        body,
        mentions,
        room_mention,
        file,
        gif,
        ..
    } = &item.kind
    else {
        return;
    };
    let Some(me) = me(&store) else { return };
    if item.sender == me || now_ms().saturating_sub(item.ts) > FRESH_MS {
        return;
    }
    let Some(room) = store
        .rooms
        .peek()
        .iter()
        .find(|r| r.room_id == item.room_id)
        .cloned()
    else {
        return;
    };
    let kind = if room.dm.is_some() {
        "dm"
    } else if *room_mention || mentions.contains(&me) {
        "mention"
    } else {
        "room"
    };
    // Un canale è «davanti» se è aperto nella sua stanza selezionata.
    let in_view = *store.view.peek() == View::Rooms
        && store.selected.peek().as_deref().is_some_and(|sel| {
            sel == item.room_id
                || (room.parent.as_deref() == Some(sel)
                    && store.channel.peek().get(sel) == Some(&item.room_id))
        });
    // Contatore nella barra laterale per DM e menzioni non lette.
    if !in_view && kind != "room" {
        let mut unread = store.unread;
        *unread.write().entry(item.room_id.clone()).or_default() += 1;
    }
    let text = match (file, gif) {
        (Some(f), _) => format!("📎 {}", f.name),
        (None, Some(_)) => "GIF".to_string(),
        (None, None) => body.chars().take(140).collect(),
    };
    let parent_name = room.parent.as_ref().and_then(|p| {
        store
            .rooms
            .peek()
            .iter()
            .find(|r| &r.room_id == p)
            .map(|r| r.name.clone())
    });
    let (rid, sender) = (item.room_id.clone(), item.sender.clone());
    spawn_forever(async move {
        let who = member_name(store, &rid, &sender).await;
        let title = if room.dm.is_some() {
            who
        } else if let Some(p) = &parent_name {
            format!("{who} in {p} #{}", room.name)
        } else {
            format!("{who} in {}", room.name)
        };
        sound(format!(
            "message({}, {}, {}, {}, {in_view})",
            js_str(kind),
            js_str(&title),
            js_str(&text),
            js_str(&rid),
        ));
    });
}

/// Avviso di chiamata ricevuto: mostra il banner e suona, finché l'avviso scade, chi
/// chiama esce dalla chiamata o l'utente risponde.
pub fn on_call(mut store: Store, n: CallNotify) {
    let Some(me) = me(&store) else { return };
    if n.sender == me || n.expired(now_ms()) || store.call.peek().is_in(&n.room_id) {
        return;
    }
    // Invito rivolto ad altri.
    if !n.targets.is_empty() && !n.targets.contains(&me) {
        return;
    }
    let Some(room) = store
        .rooms
        .peek()
        .iter()
        .find(|r| r.room_id == n.room_id)
        .cloned()
    else {
        return;
    };
    spawn_forever(async move {
        let caller = member_name(store, &n.room_id, &n.sender).await;
        let dm = room.dm.is_some();
        let invited = !n.targets.is_empty();
        let ring = n.ring || dm || invited;
        let incoming = IncomingCall {
            notify: n.clone(),
            caller: caller.clone(),
            room_name: room.name.clone(),
            dm,
            invited,
        };
        store.incoming.set(Some(incoming));
        let body = if dm {
            "Chiamata in arrivo".to_string()
        } else if invited {
            format!("Ti invita nella chiamata in {}", room.name)
        } else {
            format!("Chiamata avviata in {}", room.name)
        };
        sound(format!(
            "incoming({ring}, {}, {}, {})",
            js_str(&caller),
            js_str(&body),
            js_str(&n.event_id)
        ));
        watch(store, n).await;
    });
}

/// Toglie il banner quando l'avviso non vale più.
async fn watch(mut store: Store, n: CallNotify) {
    let current = |store: &Store| {
        store
            .incoming
            .peek()
            .as_ref()
            .is_some_and(|i| i.notify.event_id == n.event_id)
    };
    // Chi chiama potrebbe non risultare ancora in LiveKit: la chiamata si considera
    // finita solo dopo averlo visto almeno una volta.
    let mut seen = false;
    loop {
        crate::ui::call::sleep_ms(3000).await;
        if !current(&store) {
            return; // risposto, rifiutato o sostituito da un altro avviso
        }
        if n.expired(now_ms()) || store.call.peek().is_in(&n.room_id) {
            break;
        }
        if let Some(api) = store.api.peek().clone()
            && let Ok(users) = api.call_participants(&n.room_id).await
        {
            if users.contains(&n.sender) {
                seen = true;
            } else if seen || (users.is_empty() && now_ms() > n.ts + 10_000) {
                break; // ha riattaccato
            }
        }
    }
    if current(&store) {
        store.incoming.set(None);
        stop_ring();
    }
}

/// Chiude il banner (dopo una risposta o un rifiuto).
pub fn dismiss(mut store: Store) {
    store.incoming.set(None);
    stop_ring();
}
