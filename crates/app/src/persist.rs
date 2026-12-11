//! Persistenza della sessione: file su desktop/mobile, localStorage sul web.
use matrix_sdk::authentication::matrix::MatrixSession;
use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize)]
pub struct SavedSession {
    pub homeserver: String,
    pub api_url: String,
    /// Identificativo dello store locale (sqlite dir / database IndexedDB).
    pub store_id: String,
    pub session: MatrixSession,
}

#[cfg(not(target_arch = "wasm32"))]
mod imp {
    use std::path::PathBuf;

    #[cfg(not(target_os = "android"))]
    fn dirs() -> Option<directories::ProjectDirs> {
        directories::ProjectDirs::from("it", "faxmachine", "fax-machine")
    }

    /// Android: `directories` ricava i percorsi da `$HOME`, che per un'app vale `/` (file
    /// system in sola lettura: «failed to create the database's parent directory»). La
    /// cartella privata dell'app è `/data/data/<pacchetto>/files`, col nome del pacchetto
    /// letto da `/proc/self/cmdline` (il processo di un'app si chiama come il pacchetto).
    #[cfg(target_os = "android")]
    pub fn data_dir() -> PathBuf {
        let cmdline = std::fs::read("/proc/self/cmdline").unwrap_or_default();
        let package = String::from_utf8_lossy(cmdline.split(|b| *b == 0).next().unwrap_or(&[]))
            .split(':')
            .next()
            .unwrap_or_default()
            .trim()
            .to_string();
        if package.is_empty() || package.contains('/') {
            return std::env::temp_dir().join("fax-machine");
        }
        PathBuf::from(format!("/data/data/{package}/files"))
    }

    #[cfg(not(target_os = "android"))]
    pub fn data_dir() -> PathBuf {
        dirs()
            .map(|d| d.data_dir().to_path_buf())
            .unwrap_or_else(|| PathBuf::from(".fax-machine"))
    }

    pub fn read(name: &str) -> Option<String> {
        std::fs::read_to_string(data_dir().join(format!("{name}.json"))).ok()
    }

    pub fn write(name: &str, s: &str) {
        let dir = data_dir();
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(dir.join(format!("{name}.json")), s);
    }

    pub fn clear(name: &str) {
        let _ = std::fs::remove_file(data_dir().join(format!("{name}.json")));
    }
}

#[cfg(target_arch = "wasm32")]
mod imp {
    fn storage() -> Option<web_sys::Storage> {
        web_sys::window()?.local_storage().ok()?
    }

    fn key(name: &str) -> String {
        format!("fax-machine.{name}")
    }

    pub fn read(name: &str) -> Option<String> {
        storage()?.get_item(&key(name)).ok()?
    }

    pub fn write(name: &str, s: &str) {
        if let Some(st) = storage() {
            let _ = st.set_item(&key(name), s);
        }
    }

    pub fn clear(name: &str) {
        if let Some(st) = storage() {
            let _ = st.remove_item(&key(name));
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub use imp::data_dir;

pub fn load() -> Option<SavedSession> {
    serde_json::from_str(&imp::read("session")?).ok()
}

pub fn save(s: &SavedSession) {
    if let Ok(json) = serde_json::to_string(s) {
        imp::write("session", &json);
    }
}

pub fn clear() {
    imp::clear("session");
}

/// Ultima stanza aperta, legata all'utente: sopravvive al logout, così al rientro
/// lo stesso utente ritrova la stanza in cui era.
#[derive(Serialize, Deserialize)]
struct LastRoom {
    user_id: String,
    room_id: String,
}

pub fn load_last_room(user_id: &str) -> Option<String> {
    let last: LastRoom = serde_json::from_str(&imp::read("last-room")?).ok()?;
    (last.user_id == user_id).then_some(last.room_id)
}

pub fn save_last_room(user_id: &str, room_id: Option<&str>) {
    match room_id {
        Some(room_id) => {
            let last = LastRoom {
                user_id: user_id.to_string(),
                room_id: room_id.to_string(),
            };
            if let Ok(json) = serde_json::to_string(&last) {
                imp::write("last-room", &json);
            }
        }
        None => imp::clear("last-room"),
    }
}

/// Emoji usate di recente (picker della chat), dalla più recente.
pub fn load_recent_emoji() -> Vec<String> {
    imp::read("recent-emoji")
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save_recent_emoji(list: &[String]) {
    if let Ok(json) = serde_json::to_string(list) {
        imp::write("recent-emoji", &json);
    }
}

/// Scorciatoie da tastiera personalizzate (per dispositivo), JSON di `shortcuts::Shortcuts`.
pub fn load_shortcuts() -> Option<String> {
    imp::read("shortcuts")
}

pub fn save_shortcuts(json: &str) {
    imp::write("shortcuts", json);
}
