//! Scorciatoie da tastiera personalizzabili (per dispositivo).
//!
//! Le combinazioni vivono in [`SHORTCUTS`] e sono salvate con `persist`. Il listener JS
//! installato da `ui::call::listen_shortcuts` legge `window.__faxKeys`, che
//! [`sync_js`] tiene allineato. Ctrl vale anche come ⌘ su macOS.

use dioxus::prelude::*;
use serde::{Deserialize, Serialize};

/// Una combinazione: `code` è `KeyboardEvent.code` (indipendente dal layout, es. `KeyM`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Combo {
    pub code: String,
    #[serde(default)]
    pub ctrl: bool,
    #[serde(default)]
    pub shift: bool,
    #[serde(default)]
    pub alt: bool,
}

impl Combo {
    fn ctrl_shift(code: &str) -> Self {
        Combo {
            code: code.into(),
            ctrl: true,
            shift: true,
            alt: false,
        }
    }

    /// Tasti da mostrare, es. `["Ctrl", "Maiusc", "M"]`.
    pub fn keys(&self) -> Vec<String> {
        let mut v = Vec::new();
        if self.ctrl {
            v.push("Ctrl".to_string());
        }
        if self.alt {
            v.push("Alt".to_string());
        }
        if self.shift {
            v.push("Maiusc".to_string());
        }
        v.push(key_name(&self.code));
        v
    }

    pub fn label(&self) -> String {
        self.keys().join("+")
    }
}

/// Nome leggibile di un `KeyboardEvent.code`.
fn key_name(code: &str) -> String {
    if let Some(k) = code
        .strip_prefix("Key")
        .or_else(|| code.strip_prefix("Digit"))
    {
        return k.to_string();
    }
    if let Some(k) = code.strip_prefix("Numpad") {
        return format!("Tn {k}");
    }
    match code {
        "Space" => "Spazio",
        "Enter" => "Invio",
        "Backspace" => "Backspace",
        "ArrowUp" => "↑",
        "ArrowDown" => "↓",
        "ArrowLeft" => "←",
        "ArrowRight" => "→",
        "Minus" => "-",
        "Equal" => "=",
        "Comma" => ",",
        "Period" => ".",
        "Slash" => "/",
        "Backslash" => "\\",
        "Semicolon" => ";",
        "Quote" => "'",
        "BracketLeft" => "[",
        "BracketRight" => "]",
        "Backquote" => "`",
        other => other,
    }
    .to_string()
}

/// Azioni con una scorciatoia.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Mic,
    /// Audio della chiamata (quello che si sente).
    Audio,
    Cam,
    Leave,
}

impl Action {
    pub const ALL: [Action; 4] = [Action::Mic, Action::Audio, Action::Cam, Action::Leave];

    pub fn label(self) -> &'static str {
        match self {
            Action::Mic => "Silenzia / attiva il microfono",
            Action::Audio => "Disattiva / riattiva l'audio della chiamata",
            Action::Cam => "Accendi / spegni la camera",
            Action::Leave => "Esci dalla chiamata",
        }
    }

    /// Nome usato dal listener JS.
    pub fn id(self) -> &'static str {
        match self {
            Action::Mic => "mic",
            Action::Audio => "audio",
            Action::Cam => "cam",
            Action::Leave => "leave",
        }
    }
}

/// Combinazioni correnti; `None` = scorciatoia disattivata.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Shortcuts {
    pub mic: Option<Combo>,
    pub audio: Option<Combo>,
    pub cam: Option<Combo>,
    pub leave: Option<Combo>,
}

impl Default for Shortcuts {
    fn default() -> Self {
        Shortcuts {
            mic: Some(Combo::ctrl_shift("KeyM")),
            audio: Some(Combo::ctrl_shift("KeyD")),
            cam: Some(Combo::ctrl_shift("KeyE")),
            leave: Some(Combo::ctrl_shift("KeyH")),
        }
    }
}

impl Shortcuts {
    pub fn get(&self, a: Action) -> Option<&Combo> {
        match a {
            Action::Mic => self.mic.as_ref(),
            Action::Audio => self.audio.as_ref(),
            Action::Cam => self.cam.as_ref(),
            Action::Leave => self.leave.as_ref(),
        }
        .filter(|c| !c.code.is_empty())
    }

    pub fn set(&mut self, a: Action, c: Option<Combo>) {
        match a {
            Action::Mic => self.mic = c,
            Action::Audio => self.audio = c,
            Action::Cam => self.cam = c,
            Action::Leave => self.leave = c,
        }
    }

    /// Altra azione che usa già `c`.
    pub fn conflict(&self, a: Action, c: &Combo) -> Option<Action> {
        Action::ALL
            .into_iter()
            .find(|&o| o != a && self.get(o) == Some(c))
    }

    /// Combinazioni salvate. Le azioni aggiunte dopo il salvataggio prendono quella
    /// predefinita, tranne se l'utente l'aveva già scelta per altro.
    fn load(json: &str) -> Option<Self> {
        let saved: serde_json::Value = serde_json::from_str(json).ok()?;
        let mut s: Shortcuts = serde_json::from_value(saved.clone()).ok()?;
        for a in Action::ALL {
            if saved.get(a.id()).is_none()
                && let Some(c) = s.get(a).cloned()
                && s.conflict(a, &c).is_some()
            {
                s.set(a, None);
            }
        }
        Some(s)
    }

    /// Testo per i suggerimenti dei pulsanti, es. `"Ctrl+Maiusc+M"` (vuoto se disattivata).
    pub fn label(&self, a: Action) -> String {
        self.get(a).map(Combo::label).unwrap_or_default()
    }
}

pub static SHORTCUTS: GlobalSignal<Shortcuts> = Signal::global(|| {
    crate::persist::load_shortcuts()
        .and_then(|s| Shortcuts::load(&s))
        .unwrap_or_default()
});

/// Salva e applica le nuove combinazioni.
pub fn save(s: Shortcuts) {
    if let Ok(json) = serde_json::to_string(&s) {
        crate::persist::save_shortcuts(&json);
    }
    *SHORTCUTS.write() = s;
    sync_js();
}

/// Passa le combinazioni correnti al listener JS (`window.__faxKeys`).
pub fn sync_js() {
    let s = SHORTCUTS.peek().clone();
    let map: serde_json::Map<String, serde_json::Value> = Action::ALL
        .into_iter()
        .filter_map(|a| Some((a.id().to_string(), serde_json::to_value(s.get(a)?).ok()?)))
        .collect();
    let json = serde_json::Value::Object(map);
    document::eval(&format!("window.__faxKeys = {json};"));
}

/// Aspetta il prossimo tasto premuto (per registrare una scorciatoia). `Ok(None)` se
/// l'utente preme Esc; errore se la combinazione non ha Ctrl/⌘ o Alt.
pub async fn record() -> Result<Option<Combo>, String> {
    #[derive(Deserialize)]
    struct Ev {
        code: String,
        ctrl: bool,
        shift: bool,
        alt: bool,
    }
    let mut ev = document::eval(
        r#"window.__faxRecording = true;
const mods = ["ControlLeft","ControlRight","ShiftLeft","ShiftRight","AltLeft","AltRight","MetaLeft","MetaRight","OSLeft","OSRight"];
const ev = await new Promise((resolve) => {
  const h = (e) => {
    if (mods.includes(e.code) || e.repeat) return;
    e.preventDefault();
    e.stopPropagation();
    window.removeEventListener("keydown", h, true);
    resolve({ code: e.code, ctrl: e.ctrlKey || e.metaKey, shift: e.shiftKey, alt: e.altKey });
  };
  window.__faxRecordCancel = () => { window.removeEventListener("keydown", h, true); resolve({ code: "Escape", ctrl: false, shift: false, alt: false }); };
  window.addEventListener("keydown", h, true);
});
window.__faxRecording = false;
dioxus.send(ev);"#,
    );
    let e: Ev = ev.recv().await.map_err(|e| e.to_string())?;
    if e.code == "Escape" && !e.ctrl && !e.alt && !e.shift {
        return Ok(None);
    }
    if !e.ctrl && !e.alt {
        return Err(
            "Usa almeno Ctrl (⌘ su macOS) o Alt, così la scorciatoia non scatta mentre scrivi."
                .into(),
        );
    }
    Ok(Some(Combo {
        code: e.code,
        ctrl: e.ctrl,
        shift: e.shift,
        alt: e.alt,
    }))
}

/// Interrompe una registrazione in corso (es. la card viene smontata).
pub fn cancel_record() {
    document::eval("window.__faxRecordCancel && window.__faxRecordCancel();");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn etichette() {
        assert_eq!(Shortcuts::default().label(Action::Mic), "Ctrl+Maiusc+M");
        let c = Combo {
            code: "Digit5".into(),
            ctrl: false,
            shift: false,
            alt: true,
        };
        assert_eq!(c.label(), "Alt+5");
    }

    #[test]
    fn conflitti() {
        let s = Shortcuts::default();
        let c = Combo::ctrl_shift("KeyM");
        assert_eq!(s.conflict(Action::Cam, &c), Some(Action::Mic));
        assert_eq!(s.conflict(Action::Mic, &c), None);
    }

    #[test]
    fn json_vecchio_o_parziale() {
        let s: Shortcuts =
            serde_json::from_str(r#"{"mic":null,"cam":{"code":"KeyK","ctrl":true},"leave":null}"#)
                .unwrap();
        assert_eq!(s.get(Action::Mic), None);
        assert_eq!(s.label(Action::Cam), "Ctrl+K");
    }

    #[test]
    fn azione_nuova_su_scorciatoie_salvate() {
        let s = Shortcuts::load(r#"{"mic":{"code":"KeyM","ctrl":true}}"#).unwrap();
        assert_eq!(s.label(Action::Audio), "Ctrl+Maiusc+D");
        // La combinazione predefinita è già usata per la camera: vince la scelta dell'utente.
        let s = Shortcuts::load(r#"{"cam":{"code":"KeyD","ctrl":true,"shift":true}}"#).unwrap();
        assert_eq!(s.get(Action::Audio), None);
        assert_eq!(s.label(Action::Cam), "Ctrl+Maiusc+D");
    }
}
