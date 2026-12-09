//! Interpretazione delle risposte testuali ai comandi `!admin` di Continuwuity.
//!
//! Il server risponde in markdown, con forme diverse per ogni comando (vedi i test, presi
//! da risposte reali). Qui si riconoscono in modo esplicito:
//! - gli errori del comando (`Command failed with error:` + blocco di codice);
//! - gli errori di sintassi di clap (`error: unrecognized subcommand …`);
//! - l'esito atteso di ogni comando usato dal backend.
//!
//! Tutto ciò che non si riconosce è un errore: meglio fallire che credere riuscito un
//! comando che non lo è.

/// Esito di un comando admin.
#[derive(Debug, PartialEq, Eq)]
pub enum Reply<'a> {
    /// Il comando è andato a buon fine: corpo della risposta.
    Ok(&'a str),
    /// Il comando è fallito: messaggio d'errore del server, ripulito.
    Failed(String),
}

/// Classifica la risposta del server in successo o errore.
pub fn classify(body: &str) -> Reply<'_> {
    let trimmed = body.trim();
    if let Some(rest) = trimmed.strip_prefix("Command failed with error:") {
        let msg = code_blocks(rest)
            .into_iter()
            .next()
            .unwrap_or(rest)
            .trim()
            .to_string();
        return Reply::Failed(msg);
    }
    // Errori di clap: sintassi o sottocomando sconosciuto.
    if let Some(rest) = trimmed.strip_prefix("error:") {
        let first = rest.lines().next().unwrap_or_default().trim();
        return Reply::Failed(first.to_string());
    }
    if trimmed.contains("Usage: !admin") {
        return Reply::Failed("sintassi del comando admin non valida".into());
    }
    Reply::Ok(trimmed)
}

/// Contenuto dei blocchi di codice delimitati da tre backtick.
fn code_blocks(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = s;
    while let Some(start) = rest.find("```") {
        let after = &rest[start + 3..];
        // Salta l'eventuale etichetta della lingua sulla riga di apertura.
        let body_start = after.find('\n').map_or(0, |i| i + 1);
        let Some(end) = after[body_start..].find("```") else {
            break;
        };
        out.push(&after[body_start..body_start + end]);
        rest = &after[body_start + end + 3..];
    }
    out
}

/// Un MXID locale e sintatticamente valido (`@localpart:server`).
fn is_local_mxid(s: &str, server_name: &str) -> bool {
    let Some(rest) = s.strip_prefix('@') else {
        return false;
    };
    let Some((local, server)) = rest.split_once(':') else {
        return false;
    };
    server == server_name
        && !local.is_empty()
        && local
            .chars()
            .all(|c| matches!(c, 'a'..='z' | '0'..='9' | '.' | '_' | '-' | '=' | '/' | '+'))
}

/// Utenti di `users list`: un MXID per riga dentro il blocco di codice.
///
/// Se il formato cambiasse (niente blocco di codice), si ripiega sulle parole della
/// risposta che sono MXID locali validi.
pub fn parse_user_list(body: &str, server_name: &str) -> Result<Vec<String>, String> {
    let body = match classify(body) {
        Reply::Ok(b) => b,
        Reply::Failed(e) => return Err(e),
    };
    let candidates: Vec<&str> = match code_blocks(body).first() {
        Some(block) => block.lines().collect(),
        None => body.split_whitespace().collect(),
    };
    let mut users: Vec<String> = candidates
        .into_iter()
        .map(|t| {
            t.trim()
                .trim_matches(|c: char| matches!(c, '`' | ',' | '*' | '-'))
        })
        .map(str::trim)
        .filter(|t| is_local_mxid(t, server_name))
        .map(str::to_string)
        .collect();
    users.sort();
    users.dedup();
    // Il conteggio iniziale («Found N local user account(s)») fa da controllo.
    if let Some(n) = declared_count(body)
        && n != users.len()
    {
        tracing::warn!(
            dichiarati = n,
            letti = users.len(),
            "users list: conteggio diverso da quello dichiarato"
        );
    }
    Ok(users)
}

fn declared_count(body: &str) -> Option<usize> {
    let rest = body.trim_start().strip_prefix("Found ")?;
    rest.split_whitespace().next()?.parse().ok()
}

/// Esito di `users create <localpart> <password>`.
///
/// La risposta riuscita riporta la password in chiaro: non va mai copiata in un errore o
/// in un log, quindi qui si restituiscono solo messaggi costruiti da noi.
pub fn check_created(body: &str, user_id: &str) -> Result<(), String> {
    match classify(body) {
        Reply::Failed(e) => Err(translate(&e)),
        Reply::Ok(b) if b.contains(&format!("Created user {user_id}")) => Ok(()),
        Reply::Ok(_) => Err(format!(
            "risposta inattesa del server alla creazione di {user_id}"
        )),
    }
}

/// Vero se `users create` è fallito perché il nome utente è già preso. È l'unico controllo
/// affidabile: Continuwuity (v26.11) risponde 200 `{}` al profilo di un utente inesistente.
pub fn username_taken(body: &str) -> bool {
    matches!(classify(body), Reply::Failed(e) if e.contains("Username is not available"))
}

/// Esito di `users make-user-admin <mxid>`.
pub fn check_made_admin(body: &str, user_id: &str) -> Result<(), String> {
    match classify(body) {
        Reply::Failed(e) => Err(translate(&e)),
        Reply::Ok(b) if b.contains(user_id) && b.contains("granted admin") => Ok(()),
        Reply::Ok(b) => Err(format!("risposta inattesa a make-user-admin: {b}")),
    }
}

/// Esito di `users deactivate <mxid>`.
pub fn check_deactivated(body: &str, user_id: &str) -> Result<(), String> {
    match classify(body) {
        Reply::Failed(e) => Err(translate(&e)),
        Reply::Ok(b) if b.contains(user_id) && b.contains("has been deactivated") => Ok(()),
        Reply::Ok(b) => Err(format!("risposta inattesa a deactivate: {b}")),
    }
}

/// Esito di `users reset-password <mxid> <password>`. Come per la creazione, la risposta
/// riporta la password: non si copia mai nei messaggi d'errore.
pub fn check_password_reset(body: &str, user_id: &str) -> Result<(), String> {
    match classify(body) {
        Reply::Failed(e) => Err(translate(&e)),
        Reply::Ok(b) if b.contains("Successfully reset the password") && b.contains(user_id) => {
            Ok(())
        }
        Reply::Ok(_) => Err(format!(
            "risposta inattesa del server al cambio password di {user_id}"
        )),
    }
}

/// Esito di `users force-demote <mxid> <admin room>`.
pub fn check_demoted(body: &str, user_id: &str) -> Result<(), String> {
    match classify(body) {
        Reply::Failed(e) => Err(translate(&e)),
        Reply::Ok(b) if b.contains(user_id) && b.contains("demoted") => Ok(()),
        Reply::Ok(b) => Err(format!("risposta inattesa a force-demote: {b}")),
    }
}

/// Esito di `users force-leave-room <mxid> <admin room>`.
pub fn check_left(body: &str, user_id: &str) -> Result<(), String> {
    match classify(body) {
        Reply::Failed(e) => Err(translate(&e)),
        Reply::Ok(b) if b.contains(user_id) && b.contains("has left") => Ok(()),
        Reply::Ok(b) => Err(format!("risposta inattesa a force-leave-room: {b}")),
    }
}

/// Traduce gli errori noti di Continuwuity; gli altri restano in inglese.
fn translate(e: &str) -> String {
    let known = [
        ("Username is not available", "il nome utente è già in uso"),
        ("This account does not exist", "l'account non esiste"),
        ("The provided user does not exist", "l'account non esiste"),
        ("This account is deactivated", "l'account è già disattivato"),
        (
            "Not allowed to deactivate the server service account",
            "non si può disattivare l'account di servizio del server",
        ),
    ];
    known
        .iter()
        .find(|(en, _)| e.contains(en))
        .map_or_else(|| e.to_string(), |(_, it)| (*it).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = "Found 3 local user account(s):\n```\n@admin:localhost\n@alice:localhost\n@fax-bot:localhost\n```";

    #[test]
    fn lista_utenti() {
        let users = parse_user_list(LIST, "localhost").unwrap();
        assert_eq!(
            users,
            ["@admin:localhost", "@alice:localhost", "@fax-bot:localhost"]
        );
    }

    #[test]
    fn lista_scarta_altri_server_e_spazzatura() {
        let body =
            "Found 2 local user account(s):\n```\n@a:localhost\n@b:altro.org\nnon un utente\n```";
        assert_eq!(
            parse_user_list(body, "localhost").unwrap(),
            ["@a:localhost"]
        );
    }

    #[test]
    fn lista_senza_blocco() {
        let body = "Utenti: `@a:localhost`, `@b:localhost`";
        assert_eq!(
            parse_user_list(body, "localhost").unwrap(),
            ["@a:localhost", "@b:localhost"]
        );
    }

    #[test]
    fn lista_con_errore() {
        let body = "error: unrecognized subcommand 'lis'\n\nUsage: !admin <COMMAND>\n";
        assert_eq!(
            parse_user_list(body, "localhost").unwrap_err(),
            "unrecognized subcommand 'lis'"
        );
    }

    #[test]
    fn creazione_riuscita() {
        let body = "| level | span | message |\n| ------: | :-----: | :------- |\n|  INFO |   command    | Created new user account for @p:localhost |\n\nCreated user @p:localhost with password `segreta123`";
        assert!(check_created(body, "@p:localhost").is_ok());
    }

    #[test]
    fn creazione_fallita_tradotta() {
        let body = "Command failed with error:\n```\nUsername is not available.\n```";
        assert_eq!(
            check_created(body, "@p:localhost").unwrap_err(),
            "il nome utente è già in uso"
        );
    }

    #[test]
    fn nome_utente_preso() {
        let taken = "Command failed with error:\n```\nUsername is not available.\n```";
        assert!(username_taken(taken));
        let other = "Command failed with error:\n```\nSomething else.\n```";
        assert!(!username_taken(other));
        assert!(!username_taken(
            "Created user @p:localhost with password `x`"
        ));
    }

    #[test]
    fn creazione_inattesa_non_mostra_la_password() {
        let body = "Something with password `segreta123`";
        let err = check_created(body, "@p:localhost").unwrap_err();
        assert!(!err.contains("segreta123"));
    }

    #[test]
    fn disattivazione() {
        assert!(
            check_deactivated("User @p:localhost has been deactivated", "@p:localhost").is_ok()
        );
        assert_eq!(
            check_deactivated(
                "Command failed with error:\n```\nThis account is deactivated.\n```",
                "@p:localhost"
            )
            .unwrap_err(),
            "l'account è già disattivato"
        );
        // Un altro utente nella risposta non vale come conferma.
        assert!(
            check_deactivated("User @q:localhost has been deactivated", "@p:localhost").is_err()
        );
    }

    #[test]
    fn reset_password() {
        let ok = "Successfully reset the password for user @a:localhost: `Segreta12345`\nAll existing sessions have been logged out.";
        assert!(check_password_reset(ok, "@a:localhost").is_ok());
        let err = "Command failed with error:\n```\nThe provided user does not exist.\n```";
        assert_eq!(
            check_password_reset(err, "@x:localhost").unwrap_err(),
            "l'account non esiste"
        );
        // La password non finisce mai nell'errore.
        let odd = "Qualcosa con `Segreta12345`";
        assert!(
            !check_password_reset(odd, "@a:localhost")
                .unwrap_err()
                .contains("Segreta")
        );
    }

    #[test]
    fn revoca_admin() {
        let d = "User @a:localhost demoted themselves to the room default power level in !r:localhost - $ev";
        assert!(check_demoted(d, "@a:localhost").is_ok());
        assert!(check_left("@a:localhost has left !r:localhost.", "@a:localhost").is_ok());
        assert!(check_left("Command failed with error:\n```\nnope\n```", "@a:localhost").is_err());
    }

    #[test]
    fn promozione_admin() {
        assert!(
            check_made_admin(
                "@p:localhost has been granted admin privileges.",
                "@p:localhost"
            )
            .is_ok()
        );
    }
}
