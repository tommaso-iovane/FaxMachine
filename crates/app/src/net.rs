//! Stato della rete e piccole utilità per le connessioni lente.

/// Millisecondi dall'epoch Unix.
pub fn now_ms() -> u64 {
    #[cfg(target_arch = "wasm32")]
    {
        js_sys::Date::now() as u64
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0)
    }
}

/// Connessione lenta o risparmio dati attivo: si evita il lavoro che non serve subito
/// (es. il precaricamento delle stanze). Solo sul web, con la Network Information API;
/// altrove (o se il browser non la espone) è sempre falso.
pub fn constrained() -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        use js_sys::Reflect;
        let Some(nav) = web_sys::window().map(|w| w.navigator()) else {
            return false;
        };
        let Ok(conn) = Reflect::get(&nav, &"connection".into()) else {
            return false;
        };
        if conn.is_undefined() || conn.is_null() {
            return false;
        }
        let save_data = Reflect::get(&conn, &"saveData".into())
            .ok()
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let slow = Reflect::get(&conn, &"effectiveType".into())
            .ok()
            .and_then(|v| v.as_string())
            .is_some_and(|t| matches!(t.as_str(), "slow-2g" | "2g" | "3g"));
        save_data || slow
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        false
    }
}
