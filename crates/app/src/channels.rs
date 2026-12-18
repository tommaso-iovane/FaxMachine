//! Canali e ruoli delle stanze, come su Discord.
//!
//! Un canale è una stanza Matrix figlia della stanza (`m.space.child` nella stanza,
//! `m.space.parent` nel canale) con join rule `restricted`: chi è membro della stanza vi
//! entra da solo. Il canale «General» è la stanza stessa. File, chiamata e membri restano
//! della stanza; chat e bacheca sono del canale.
//!
//! I ruoli sono livelli di potere Matrix (vedi le costanti `shared::*_POWER`).
use matrix_sdk::{
    Client, Room, RoomState,
    ruma::{
        Int, RoomId, UserId,
        events::{
            AnyRoomAccountDataEventContent, MessageLikeEventType, RoomAccountDataEventType,
            StateEventType, TimelineEventType,
            room::power_levels::{RoomPowerLevelsEventContent, UserPowerLevel},
        },
        serde::Raw,
    },
};
use serde_json::{Value, json};
use shared::{BOARD_POST_EVENT_TYPE, GUEST_POWER, MEMBER_POWER, MODERATOR_POWER, OWNER_POWER};

use crate::matrix::Mx;

/// Nome mostrato per la stanza stessa nell'elenco dei canali.
pub const GENERAL: &str = "General";

/// Campo del contenuto di `m.space.child` con il tipo del canale (`"voice"` per i vocali;
/// assente = testuale).
pub const KIND_KEY: &str = "it.faxmachine.kind";

/// Account data della stanza: istante (ms) dell'ultimo post della bacheca letto.
pub const BOARD_READ_TYPE: &str = "it.faxmachine.board_read";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Role {
    Guest,
    Member,
    Moderator,
    Owner,
}

impl Role {
    /// Dal più alto al più basso, per i menu.
    pub const ALL: [Role; 4] = [Role::Owner, Role::Moderator, Role::Member, Role::Guest];

    pub fn of(power: i64) -> Role {
        if power >= OWNER_POWER {
            Role::Owner
        } else if power >= MODERATOR_POWER {
            Role::Moderator
        } else if power >= MEMBER_POWER {
            Role::Member
        } else {
            Role::Guest
        }
    }

    pub fn level(self) -> i64 {
        match self {
            Role::Owner => OWNER_POWER,
            Role::Moderator => MODERATOR_POWER,
            Role::Member => MEMBER_POWER,
            Role::Guest => GUEST_POWER,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Role::Owner => "Proprietario",
            Role::Moderator => "Moderatore",
            Role::Member => "Membro",
            Role::Guest => "Ospite",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Role::Owner => "owner",
            Role::Moderator => "moderator",
            Role::Member => "member",
            Role::Guest => "guest",
        }
    }

    pub fn from_key(k: &str) -> Option<Role> {
        Role::ALL.into_iter().find(|r| r.key() == k)
    }
}

/// Livello come numero: i creatori delle stanze v12 valgono `i64::MAX`.
pub fn power_value(p: UserPowerLevel) -> i64 {
    match p {
        UserPowerLevel::Int(i) => i.into(),
        _ => i64::MAX,
    }
}

/// Stato di una stanza rilevante per canali e ruoli, letto dallo store locale.
#[derive(Default)]
pub struct RoomMeta {
    /// Stanza madre (`m.space.parent`), se la stanza è un canale.
    pub parent: Option<String>,
    /// Canali della stanza (`m.space.child` con `via` non vuoto), testuali e vocali.
    pub children: Vec<String>,
    /// I canali vocali tra i `children`.
    pub voice: Vec<String>,
    /// Livello dell'utente corrente.
    pub power: i64,
    /// Può creare ed eliminare canali (`m.space.child`).
    pub can_channels: bool,
    /// Può pubblicare post in bacheca (gli ospiti no).
    pub can_post: bool,
    /// Istante dell'ultimo post letto (account data [`BOARD_READ_TYPE`]).
    pub board_read: Option<u64>,
}

/// Chiavi di stato con un `via` non vuoto per il tipo dato (figli o genitori), con il
/// contenuto dell'evento.
async fn linked(room: &Room, ty: &str) -> Vec<(String, Value)> {
    let Ok(events) = room.get_state_events(StateEventType::from(ty)).await else {
        return Vec::new();
    };
    events
        .into_iter()
        .filter_map(|raw| {
            let v: Value = match raw {
                matrix_sdk::deserialized_responses::RawAnySyncOrStrippedState::Sync(r) => {
                    r.deserialize_as().ok()?
                }
                matrix_sdk::deserialized_responses::RawAnySyncOrStrippedState::Stripped(r) => {
                    r.deserialize_as().ok()?
                }
            };
            let via = v["content"]["via"].as_array()?;
            if via.is_empty() {
                return None;
            }
            Some((v["state_key"].as_str()?.to_string(), v["content"].clone()))
        })
        .collect()
}

pub async fn room_meta(room: &Room) -> RoomMeta {
    let me = room.own_user_id();
    let (power, can_channels, can_post) = match room.power_levels().await {
        Ok(pl) => (
            power_value(pl.for_user(me)),
            pl.user_can_send_state(me, StateEventType::SpaceChild),
            pl.user_can_send_message(me, MessageLikeEventType::from(BOARD_POST_EVENT_TYPE)),
        ),
        Err(_) => (0, false, true),
    };
    let board_read = room
        .account_data(RoomAccountDataEventType::from(BOARD_READ_TYPE))
        .await
        .ok()
        .flatten()
        .and_then(|raw| raw.deserialize_as::<Value>().ok())
        .and_then(|v| v["content"]["ts"].as_u64());
    let linked_children = linked(room, "m.space.child").await;
    let mut children: Vec<String> = linked_children.iter().map(|(k, _)| k.clone()).collect();
    children.sort();
    let mut voice: Vec<String> = linked_children
        .into_iter()
        .filter(|(_, c)| c[KIND_KEY] == "voice")
        .map(|(k, _)| k)
        .collect();
    voice.sort();
    RoomMeta {
        parent: linked(room, "m.space.parent")
            .await
            .into_iter()
            .next()
            .map(|(k, _)| k),
        children,
        voice,
        power,
        can_channels,
        can_post,
        board_read,
    }
}

fn via(client: &Client) -> Value {
    json!([client
        .user_id()
        .map(|u| u.server_name().to_string())
        .unwrap_or_default()])
}

/// Collega alla stanza un canale appena creato dal backend (`voice`: canale vocale).
pub async fn link_channel(parent: &Room, child: &str, voice: bool) -> anyhow::Result<()> {
    let mut content = json!({ "via": via(&parent.client()), "suggested": true });
    if voice {
        content[KIND_KEY] = json!("voice");
    }
    parent
        .send_state_event_raw("m.space.child", child, content)
        .await
        .mx()?;
    Ok(())
}

/// Elimina un canale: lo scollega dalla stanza (contenuto vuoto, come prevede la
/// specifica) e lo lascia. Gli altri lo vedranno sparire e ne usciranno da soli.
pub async fn unlink_channel(parent: &Room, child: &str) -> anyhow::Result<()> {
    parent
        .send_state_event_raw("m.space.child", child, json!({}))
        .await
        .mx()?;
    if let Some(room) = parent.client().get_room(<&RoomId>::try_from(child)?) {
        let _ = room.leave().await;
    }
    Ok(())
}

/// Entra in un canale (invito ricevuto o join rule `restricted`).
pub async fn join_channel(client: &Client, child: &str) -> anyhow::Result<()> {
    let id = <&RoomId>::try_from(child)?;
    if client
        .get_room(id)
        .is_some_and(|r| r.state() == RoomState::Joined)
    {
        return Ok(());
    }
    client.join_room_by_id(id).await.mx()?;
    Ok(())
}

/// Assegna un ruolo a un utente nella stanza e nei suoi canali. Le regole degli ospiti
/// (possono scrivere ma non pubblicare post) si applicano alla stanza la prima volta.
/// Gli errori dei canali non fermano gli altri: conta la stanza.
pub async fn set_role(rooms: &[Room], user_id: &str, role: Role) -> anyhow::Result<()> {
    let uid = UserId::parse(user_id)?;
    let mut first = true;
    for room in rooms {
        let res = apply_role(room, &uid, role).await;
        if first {
            res?;
        } else if let Err(e) = res {
            tracing::warn!("ruolo non aggiornato nel canale {}: {e:#}", room.room_id());
        }
        first = false;
    }
    Ok(())
}

async fn apply_role(room: &Room, uid: &UserId, role: Role) -> anyhow::Result<()> {
    let pl = room.power_levels().await.mx()?;
    let mut content =
        RoomPowerLevelsEventContent::try_from(pl).map_err(|e| anyhow::anyhow!("{e}"))?;
    guest_rules(&mut content);
    let level = Int::new(role.level()).unwrap_or_default();
    if level == content.users_default {
        content.users.remove(uid);
    } else {
        content.users.insert(uid.to_owned(), level);
    }
    room.send_state_event(content).await.mx()?;
    Ok(())
}

/// Gli ospiti (livello negativo) possono inviare messaggi, reazioni e commenti, ma i post
/// della bacheca restano al livello dei membri.
fn guest_rules(content: &mut RoomPowerLevelsEventContent) {
    let guest = Int::new(GUEST_POWER).unwrap_or_default();
    if content.events_default > guest {
        content.events_default = guest;
    }
    content
        .events
        .entry(TimelineEventType::from(BOARD_POST_EVENT_TYPE))
        .or_insert(Int::new(MEMBER_POWER).unwrap_or_default());
}

/// Segna letta la bacheca fino all'istante `ts` (ms), su tutti i dispositivi.
pub async fn set_board_read(room: &Room, ts: u64) -> anyhow::Result<()> {
    let raw: Raw<AnyRoomAccountDataEventContent> = Raw::new(&json!({ "ts": ts }))?.cast_unchecked();
    room.set_account_data_raw(RoomAccountDataEventType::from(BOARD_READ_TYPE), raw)
        .await
        .mx()?;
    Ok(())
}
