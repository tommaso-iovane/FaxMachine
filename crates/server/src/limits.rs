//! Limite di richieste per utente: finestre fisse di un minuto, in memoria.
use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant},
};

use crate::error::{ApiError, ApiResult};

const WINDOW: Duration = Duration::from_secs(60);
/// Oltre questo numero di utenti seguiti si buttano le finestre scadute.
const MAX_KEYS: usize = 10_000;

/// Cosa si conta, con il massimo al minuto per utente.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    /// Qualunque richiesta autenticata. Una stanza piena di immagini ne fa centinaia insieme.
    Any,
    /// Richieste che ne provocano una verso Internet (anteprime dei link, GIF).
    Outgoing,
    /// Immagini generate con l'AI: ognuna consuma il credito del server.
    AiImage,
    /// Domande e voci: costano molto meno di un'immagine.
    Ai,
}

impl Kind {
    fn max(self) -> u32 {
        match self {
            Kind::Any => 1200,
            Kind::Outgoing => 120,
            Kind::AiImage => 5,
            Kind::Ai => 15,
        }
    }
}

#[derive(Default)]
pub struct Limits(Mutex<HashMap<(Kind, String), (Instant, u32)>>);

impl Limits {
    pub fn hit(&self, kind: Kind, user_id: &str) -> ApiResult<()> {
        self.hit_at(kind, user_id, Instant::now())
    }

    fn hit_at(&self, kind: Kind, user_id: &str, now: Instant) -> ApiResult<()> {
        let mut m = self.0.lock().unwrap();
        if m.len() >= MAX_KEYS {
            m.retain(|_, (start, _)| now.duration_since(*start) < WINDOW);
        }
        let (start, n) = m.entry((kind, user_id.to_string())).or_insert((now, 0));
        if now.duration_since(*start) >= WINDOW {
            (*start, *n) = (now, 0);
        }
        *n += 1;
        if *n > kind.max() {
            return Err(ApiError::TooMany);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limite_per_utente_e_tipo() {
        let (l, t) = (Limits::default(), Instant::now());
        for _ in 0..Kind::Outgoing.max() {
            assert!(l.hit_at(Kind::Outgoing, "@a:x", t).is_ok());
        }
        assert!(l.hit_at(Kind::Outgoing, "@a:x", t).is_err());
        assert!(l.hit_at(Kind::Any, "@a:x", t).is_ok());
        assert!(l.hit_at(Kind::Outgoing, "@b:x", t).is_ok());
        assert!(l.hit_at(Kind::Outgoing, "@a:x", t + WINDOW).is_ok());
    }
}
