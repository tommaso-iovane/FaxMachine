//! Comandi della chat: un messaggio che inizia con `/nome` non si invia com'è, ma fa
//! qualcosa. Per aggiungerne uno: una voce in [`COMMANDS`] e un caso in [`parse`].
use dioxus::prelude::WritableExt;

use crate::{matrix, store::Store};

pub struct Command {
    pub name: &'static str,
    /// Argomenti, mostrati nei suggerimenti.
    pub args: &'static str,
    pub help: &'static str,
}

const IMAGE: &str = "ai-generate-image";
const ASK: &str = "ask";
const DICE: &str = "roll-dice";
const SAY: &str = "say";

pub const COMMANDS: &[Command] = &[
    Command {
        name: IMAGE,
        args: "<descrizione>",
        help: "Genera un'immagine con l'AI",
    },
    Command {
        name: ASK,
        args: "<domanda>",
        help: "Chiedi all'AI: domanda e risposta vanno in chat",
    },
    Command {
        name: DICE,
        args: "[facce]",
        help: "Tira un dado (6 facce se non indicato)",
    },
    Command {
        name: SAY,
        args: "<testo>",
        help: "Leggi il testo ad alta voce nella chiamata",
    },
];

/// Cosa si può usare adesso.
#[derive(Clone, Copy)]
pub struct Available {
    /// Il server ha i comandi AI.
    pub ai: bool,
    pub in_call: bool,
}

impl Available {
    fn has(self, name: &str) -> bool {
        match name {
            IMAGE | ASK => self.ai,
            SAY => self.ai && self.in_call,
            _ => true,
        }
    }
}

const DEFAULT_FACES: u32 = 6;
const MAX_FACES: u32 = 1_000_000;

/// Cosa fare del testo scritto nel composer.
#[derive(Debug, PartialEq)]
pub enum Input {
    /// Messaggio normale da inviare.
    Text(String),
    /// Dado con questo numero di facce.
    Dice(u32),
    /// Lavoro lungo da mandare al server.
    Ai(Job),
}

#[derive(Debug, PartialEq)]
pub enum Job {
    /// Immagine da generare con questa descrizione.
    Image(String),
    Ask(String),
    /// Testo da leggere nella chiamata.
    Say(String),
}

impl Job {
    /// Testo mostrato sotto il composer mentre si aspetta.
    fn label(&self) -> &'static str {
        match self {
            Job::Image(_) => "Generazione dell'immagine…",
            Job::Ask(_) => "L'AI sta rispondendo…",
            Job::Say(_) => "Preparazione della voce…",
        }
    }
}

/// Argomento obbligatorio di `/name`, lungo al massimo `max` caratteri.
fn required(name: &str, args: &str, max: usize, example: &str) -> Result<String, String> {
    if args.is_empty() {
        return Err(format!("Manca il testo, per esempio: /{name} {example}"));
    }
    if args.chars().count() > max {
        return Err(format!("Testo troppo lungo: al massimo {max} caratteri."));
    }
    Ok(args.to_string())
}

/// Interpreta il testo del composer (già senza spazi ai lati). I percorsi come `/etc/hosts`
/// restano testo; `//` all'inizio invia un messaggio che comincia con `/`.
pub fn parse(text: &str, can: Available) -> Result<Input, String> {
    let plain = || Ok(Input::Text(text.to_string()));
    let Some(rest) = text.strip_prefix('/') else {
        return plain();
    };
    if rest.starts_with('/') {
        return Ok(Input::Text(rest.to_string()));
    }
    let (name, args) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    let args = args.trim();
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    {
        return plain();
    }
    match name.to_ascii_lowercase().as_str() {
        IMAGE => required(IMAGE, args, shared::AI_IMAGE_MAX, "un gatto astronauta")
            .map(|t| Input::Ai(Job::Image(t))),
        ASK => required(ASK, args, shared::AI_ASK_MAX, "perché il cielo è blu?")
            .map(|t| Input::Ai(Job::Ask(t))),
        SAY if !can.in_call => Err(format!("/{SAY} si può usare solo durante una chiamata.")),
        SAY => required(SAY, args, shared::AI_SPEECH_MAX, "ciao a tutti")
            .map(|t| Input::Ai(Job::Say(t))),
        DICE if args.is_empty() => Ok(Input::Dice(DEFAULT_FACES)),
        DICE => match args.parse::<u32>() {
            Ok(n) if (1..=MAX_FACES).contains(&n) => Ok(Input::Dice(n)),
            _ => Err(format!(
                "Il numero di facce va da 1 a {MAX_FACES}, per esempio: /{DICE} 20"
            )),
        },
        _ => Err(format!(
            "Comando /{name} sconosciuto. Per inviarlo come testo scrivi //{name}"
        )),
    }
}

/// Comandi da suggerire mentre si scrive il nome. Il nome completo non si suggerisce più,
/// così Invio lo esegue.
pub fn suggestions(draft: &str, can: Available) -> Vec<&'static Command> {
    let Some(q) = draft.strip_prefix('/') else {
        return Vec::new();
    };
    let q = q.to_ascii_lowercase();
    COMMANDS
        .iter()
        .filter(|c| c.name.starts_with(&q) && c.name != q)
        .filter(|c| can.has(c.name))
        .collect()
}

/// Messaggio col risultato di un dado.
pub fn roll(faces: u32) -> String {
    let n = matrix::random_below(faces) + 1;
    format!("🎲 **{n}** (da 1 a {faces})")
}

/// Nome del file di un'immagine generata: l'inizio della descrizione.
fn image_name(prompt: &str, content_type: &str) -> String {
    let clean: String = prompt
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect();
    let mut name = String::new();
    for w in clean.split_whitespace() {
        if name.chars().count() + w.chars().count() > 50 {
            break;
        }
        if !name.is_empty() {
            name.push(' ');
        }
        name.push_str(w);
    }
    if name.is_empty() {
        name.push_str("immagine");
    }
    let ext = match content_type {
        "image/jpeg" => "jpg",
        "image/webp" => "webp",
        _ => "png",
    };
    format!("{name}.{ext}")
}

/// Messaggio con domanda (citata) e risposta.
fn answer_message(question: &str, answer: &str) -> String {
    let quoted: Vec<String> = question.lines().map(|l| format!("> {l}")).collect();
    format!("{}\n\n🤖 {answer}", quoted.join("\n"))
}

/// Esegue un comando AI scritto nella stanza `room_id`. Falso se non è riuscito (errore già
/// mostrato). Non usa segnali dei componenti: continua anche se si cambia stanza.
pub async fn run(mut store: Store, room_id: &str, job: &Job) -> bool {
    let entry = (room_id.to_string(), job.label());
    store.generating.write().push(entry.clone());
    let res = match job {
        Job::Image(prompt) => image(store, room_id, prompt).await,
        Job::Ask(question) => ask(store, room_id, question).await,
        Job::Say(text) => super::soundboard::say(store, text).await,
    };
    {
        let mut g = store.generating.write();
        if let Some(i) = g.iter().position(|e| *e == entry) {
            g.remove(i);
        }
    }
    if let Err(e) = &res {
        store.set_error(format!("Comando non riuscito: {e:#}"));
    }
    res.is_ok()
}

async fn image(store: Store, room_id: &str, prompt: &str) -> anyhow::Result<()> {
    let api = store.api();
    let room = matrix::room(&store.client(), room_id)?;
    let (content_type, bytes) = api.generate_image(prompt).await?;
    let name = image_name(prompt, &content_type);
    super::chat::share_bytes(&api, &room, &name, Some(content_type), bytes, &|_, _| {}).await
}

async fn ask(store: Store, room_id: &str, question: &str) -> anyhow::Result<()> {
    let room = matrix::room(&store.client(), room_id)?;
    let answer = store.api().ask(question).await?;
    // Senza membri né `@room`: un testo scritto dall'AI non deve menzionare nessuno.
    matrix::send_text(&room, &answer_message(question, &answer), &[], false, None).await
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: Available = Available {
        ai: true,
        in_call: true,
    };
    const NO_CALL: Available = Available {
        ai: true,
        in_call: false,
    };
    const NO_AI: Available = Available {
        ai: false,
        in_call: true,
    };

    #[test]
    fn interpreta_i_comandi() {
        let parse = |s: &str| super::parse(s, ALL);
        let text = |s: &str| Ok(Input::Text(s.into()));
        assert_eq!(parse("ciao"), text("ciao"));
        assert_eq!(parse("/etc/hosts non va"), text("/etc/hosts non va"));
        assert_eq!(parse("/ ciao"), text("/ ciao"));
        assert_eq!(parse("//roll-dice"), text("/roll-dice"));
        assert_eq!(parse("/roll-dice"), Ok(Input::Dice(6)));
        assert_eq!(parse("/Roll-Dice  20"), Ok(Input::Dice(20)));
        for bad in [
            "/roll-dice 0",
            "/roll-dice -3",
            "/roll-dice x",
            "/roll-dice 9999999",
            "/ai-generate-image",
            "/ask ",
            "/say",
            "/boh",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        assert_eq!(
            parse("/ai-generate-image un gatto\nblu"),
            Ok(Input::Ai(Job::Image("un gatto\nblu".into())))
        );
        assert_eq!(parse("/ask chi?"), Ok(Input::Ai(Job::Ask("chi?".into()))));
        assert_eq!(parse("/say ciao"), Ok(Input::Ai(Job::Say("ciao".into()))));
        assert!(parse(&format!("/say {}", "a".repeat(301))).is_err());
        assert!(super::parse("/say ciao", NO_CALL).is_err());
    }

    #[test]
    fn suggerisce_i_comandi() {
        let names =
            |d: &str, can| -> Vec<&str> { suggestions(d, can).iter().map(|c| c.name).collect() };
        assert_eq!(names("/", ALL), [IMAGE, ASK, DICE, SAY]);
        assert_eq!(names("/", NO_CALL), [IMAGE, ASK, DICE]);
        assert_eq!(names("/", NO_AI), [DICE]);
        assert_eq!(names("/RO", ALL), [DICE]);
        assert!(names("/roll-dice", ALL).is_empty());
        assert!(names("/roll-dice ", ALL).is_empty());
        assert!(names("ciao /ro", ALL).is_empty());
    }

    #[test]
    fn domanda_citata() {
        assert_eq!(answer_message("a\nb", "c"), "> a\n> b\n\n🤖 c");
    }

    #[test]
    fn dado_nei_limiti() {
        let mut seen = std::collections::HashSet::new();
        for _ in 0..500 {
            let n = matrix::random_below(6);
            assert!(n < 6);
            seen.insert(n);
        }
        assert_eq!(seen.len(), 6);
        assert_eq!(roll(1), "🎲 **1** (da 1 a 1)");
    }

    #[test]
    fn nome_dell_immagine() {
        assert_eq!(
            image_name("un gatto, ../blu!", "image/webp"),
            "un gatto blu.webp"
        );
        assert_eq!(image_name("???", "image/png"), "immagine.png");
        assert!(image_name(&"parola ".repeat(40), "image/jpeg").len() < 60);
    }
}
