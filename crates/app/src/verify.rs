//! Verifica delle sessioni (E2EE) con il confronto delle emoji (SAS).
//!
//! Il flusso è lo stesso da entrambi i lati, guidato dagli stati di matrix-sdk:
//! - chi avvia chiede la verifica a un'altra sessione (`Device::request_verification`);
//! - l'altra sessione riceve la richiesta (evento to-device) e la accetta;
//! - chi ha avviato, a richiesta pronta, avvia SAS; l'altra parte lo accetta;
//! - scambiate le chiavi, entrambi vedono 7 emoji e confermano se coincidono.
//!
//! Lo stato per la UI sta in `Store::verification`; il dialogo è `ui::verify`.
use dioxus::{core::spawn_forever, prelude::*};
use futures::StreamExt;
use matrix_sdk::{
    Client,
    encryption::verification::{
        SasState, SasVerification, Verification, VerificationRequest, VerificationRequestState,
    },
    ruma::{OwnedDeviceId, UserId},
};

use crate::{matrix::Mx, store::Store};

/// Fase della verifica mostrata nel dialogo.
#[derive(Clone, Debug, PartialEq)]
pub enum Phase {
    /// Richiesta inviata: si aspetta che l'altra sessione accetti.
    Waiting,
    /// Richiesta ricevuta da un'altra sessione: accettare o rifiutare.
    Incoming,
    /// Richiesta accettata, in attesa delle emoji.
    Starting,
    /// Emoji da confrontare (simbolo, nome in italiano).
    Emojis(Vec<(String, String)>),
    /// Confermato da questa parte, si aspetta l'altra.
    Confirmed,
    Done,
    Cancelled(String),
}

/// Verifica in corso. Gli handle dell'SDK servono per le azioni dei pulsanti.
#[derive(Clone)]
pub struct Flow {
    pub request: VerificationRequest,
    pub sas: Option<SasVerification>,
    pub phase: Phase,
    /// Nome (o id) dell'altra sessione.
    pub other: String,
}

impl PartialEq for Flow {
    fn eq(&self, other: &Self) -> bool {
        self.request.flow_id() == other.request.flow_id()
            && self.phase == other.phase
            && self.other == other.other
    }
}

fn set_phase(mut store: Store, flow_id: &str, phase: Phase) {
    let mut v = store.verification.write();
    if let Some(f) = v.as_mut().filter(|f| f.request.flow_id() == flow_id) {
        f.phase = phase;
    }
}

fn set_sas(mut store: Store, flow_id: &str, sas: SasVerification) {
    let mut v = store.verification.write();
    if let Some(f) = v.as_mut().filter(|f| f.request.flow_id() == flow_id) {
        f.sas = Some(sas);
    }
}

fn cancel_reason(info: matrix_sdk::encryption::verification::CancelInfo) -> String {
    if info.cancelled_by_us() {
        "Verifica annullata.".into()
    } else {
        format!(
            "L'altra sessione ha annullato la verifica ({}).",
            info.reason()
        )
    }
}

/// Nome della sessione `device_id` dell'utente corrente (o il suo id).
async fn device_label(client: &Client, device_id: &str) -> String {
    let Some(user) = client.user_id() else {
        return device_id.to_string();
    };
    match client
        .encryption()
        .get_device(user, &OwnedDeviceId::from(device_id))
        .await
    {
        Ok(Some(d)) => d
            .display_name()
            .map(|n| format!("{n} ({device_id})"))
            .unwrap_or_else(|| device_id.to_string()),
        _ => device_id.to_string(),
    }
}

/// Avvia la verifica di un'altra propria sessione.
pub async fn start(mut store: Store, device_id: String) -> anyhow::Result<()> {
    let client = store.client();
    let user = client
        .user_id()
        .ok_or_else(|| anyhow::anyhow!("sessione assente"))?
        .to_owned();
    let device = client
        .encryption()
        .get_device(&user, &OwnedDeviceId::from(device_id.as_str()))
        .await
        .mx()?
        .ok_or_else(|| anyhow::anyhow!("sessione sconosciuta: aggiorna l'elenco e riprova"))?;
    let request = device.request_verification().await.mx()?;
    store.verification.set(Some(Flow {
        request: request.clone(),
        sas: None,
        phase: Phase::Waiting,
        other: device_label(&client, &device_id).await,
    }));
    spawn_forever(drive(store, request));
    Ok(())
}

/// Richiesta in arrivo (evento to-device): la si mostra, salvo che un'altra verifica sia
/// già aperta.
pub async fn incoming(mut store: Store, user_id: String, flow_id: String) {
    let Some(client) = store.client.peek().clone() else {
        return;
    };
    let Ok(user) = UserId::parse(user_id.as_str()) else {
        return;
    };
    // Solo le proprie sessioni: la verifica di altri utenti non è ancora supportata.
    if client.user_id() != Some(user.as_ref()) {
        return;
    }
    let Some(request) = client
        .encryption()
        .get_verification_request(&user, &flow_id)
        .await
    else {
        return;
    };
    if request.we_started() || request.is_done() || request.is_cancelled() {
        return;
    }
    if store
        .verification
        .peek()
        .as_ref()
        .is_some_and(|f| !matches!(f.phase, Phase::Done | Phase::Cancelled(_)))
    {
        return;
    }
    let other = match request.state() {
        VerificationRequestState::Requested {
            other_device_data, ..
        } => device_label(&client, other_device_data.device_id().as_str()).await,
        _ => "un'altra sessione".into(),
    };
    store.verification.set(Some(Flow {
        request: request.clone(),
        sas: None,
        phase: Phase::Incoming,
        other,
    }));
    spawn_forever(drive(store, request));
}

/// Segue gli stati della richiesta fino a SAS, poi quelli di SAS.
async fn drive(store: Store, request: VerificationRequest) {
    let flow_id = request.flow_id().to_string();
    let mut changes = request.changes();
    let mut state = Some(request.state());
    let mut sas_started = false;
    while let Some(s) = match state.take() {
        Some(s) => Some(s),
        None => changes.next().await,
    } {
        match s {
            VerificationRequestState::Ready { .. } if request.we_started() && !sas_started => {
                sas_started = true;
                set_phase(store, &flow_id, Phase::Starting);
                if let Err(e) = request.start_sas().await {
                    set_phase(store, &flow_id, Phase::Cancelled(format!("{e}")));
                    return;
                }
            }
            VerificationRequestState::Ready { .. } => set_phase(store, &flow_id, Phase::Starting),
            VerificationRequestState::Transitioned {
                verification: Verification::SasV1(sas),
                ..
            } => {
                drive_sas(store, &flow_id, sas).await;
                return;
            }
            VerificationRequestState::Transitioned { .. } => {
                // QR o altri metodi: non gestiti.
                let _ = request.cancel().await;
            }
            VerificationRequestState::Done => {
                set_phase(store, &flow_id, Phase::Done);
                return;
            }
            VerificationRequestState::Cancelled(info) => {
                set_phase(store, &flow_id, Phase::Cancelled(cancel_reason(info)));
                return;
            }
            _ => {}
        }
    }
}

async fn drive_sas(store: Store, flow_id: &str, sas: SasVerification) {
    set_sas(store, flow_id, sas.clone());
    if !sas.we_started()
        && let Err(e) = sas.accept().await
    {
        set_phase(store, flow_id, Phase::Cancelled(format!("{e}")));
        return;
    }
    let mut changes = sas.changes();
    let mut state = Some(sas.state());
    while let Some(s) = match state.take() {
        Some(s) => Some(s),
        None => changes.next().await,
    } {
        match s {
            SasState::KeysExchanged {
                emojis: Some(e), ..
            } => {
                let list = e
                    .emojis
                    .iter()
                    .map(|e| (e.symbol.to_string(), emoji_name(e.description).to_string()))
                    .collect();
                set_phase(store, flow_id, Phase::Emojis(list));
            }
            SasState::KeysExchanged { emojis: None, .. } => {
                let _ = sas.cancel().await;
            }
            SasState::Confirmed => set_phase(store, flow_id, Phase::Confirmed),
            SasState::Done { .. } => {
                set_phase(store, flow_id, Phase::Done);
                return;
            }
            SasState::Cancelled(info) => {
                set_phase(store, flow_id, Phase::Cancelled(cancel_reason(info)));
                return;
            }
            _ => {}
        }
    }
}

/// Azioni del dialogo.
pub async fn accept(store: Store) -> anyhow::Result<()> {
    let Some(f) = store.verification.peek().clone() else {
        return Ok(());
    };
    set_phase(store, f.request.flow_id(), Phase::Starting);
    f.request.accept().await.mx()
}

pub async fn confirm(store: Store) -> anyhow::Result<()> {
    let Some(sas) = store
        .verification
        .peek()
        .as_ref()
        .and_then(|f| f.sas.clone())
    else {
        return Ok(());
    };
    sas.confirm().await.mx()
}

pub async fn mismatch(store: Store) -> anyhow::Result<()> {
    let Some(sas) = store
        .verification
        .peek()
        .as_ref()
        .and_then(|f| f.sas.clone())
    else {
        return Ok(());
    };
    sas.mismatch().await.mx()
}

/// Annulla la verifica in corso (o chiude il dialogo se è già finita).
pub async fn cancel(mut store: Store) {
    let flow = store.verification.peek().clone();
    store.verification.set(None);
    if let Some(f) = flow
        && !matches!(f.phase, Phase::Done | Phase::Cancelled(_))
    {
        match f.sas {
            Some(sas) => {
                let _ = sas.cancel().await;
            }
            None => {
                let _ = f.request.cancel().await;
            }
        }
    }
}

/// Nomi italiani delle emoji SAS (spec Matrix, `sas-emoji.json`); se manca, l'inglese.
fn emoji_name(en: &str) -> &str {
    match en {
        "Dog" => "Cane",
        "Cat" => "Gatto",
        "Lion" => "Leone",
        "Horse" => "Cavallo",
        "Unicorn" => "Unicorno",
        "Pig" => "Maiale",
        "Elephant" => "Elefante",
        "Rabbit" => "Coniglio",
        "Panda" => "Panda",
        "Rooster" => "Gallo",
        "Penguin" => "Pinguino",
        "Turtle" => "Tartaruga",
        "Fish" => "Pesce",
        "Octopus" => "Polpo",
        "Butterfly" => "Farfalla",
        "Flower" => "Fiore",
        "Tree" => "Albero",
        "Cactus" => "Cactus",
        "Mushroom" => "Fungo",
        "Globe" => "Globo",
        "Moon" => "Luna",
        "Cloud" => "Nuvola",
        "Fire" => "Fuoco",
        "Banana" => "Banana",
        "Apple" => "Mela",
        "Strawberry" => "Fragola",
        "Corn" => "Mais",
        "Pizza" => "Pizza",
        "Cake" => "Torta",
        "Heart" => "Cuore",
        "Smiley" => "Sorriso",
        "Robot" => "Robot",
        "Hat" => "Cappello",
        "Glasses" => "Occhiali",
        "Spanner" | "Wrench" => "Chiave inglese",
        "Santa" => "Babbo Natale",
        "Thumbs up" | "Thumbs Up" => "Pollice in su",
        "Umbrella" => "Ombrello",
        "Hourglass" => "Clessidra",
        "Clock" => "Orologio",
        "Gift" => "Regalo",
        "Light Bulb" => "Lampadina",
        "Book" => "Libro",
        "Pencil" => "Matita",
        "Paperclip" => "Graffetta",
        "Scissors" => "Forbici",
        "Lock" => "Lucchetto",
        "Key" => "Chiave",
        "Hammer" => "Martello",
        "Telephone" => "Telefono",
        "Flag" => "Bandiera",
        "Train" => "Treno",
        "Bicycle" => "Bicicletta",
        "Aeroplane" => "Aereo",
        "Rocket" => "Razzo",
        "Trophy" => "Trofeo",
        "Ball" => "Palla",
        "Guitar" => "Chitarra",
        "Trumpet" => "Tromba",
        "Bell" => "Campana",
        "Anchor" => "Ancora",
        "Headphones" => "Cuffie",
        "Folder" => "Cartella",
        "Pin" => "Puntina",
        other => other,
    }
}
