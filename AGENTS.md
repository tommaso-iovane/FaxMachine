# AGENTS.md

Istruzioni per gli agenti (Claude Code, Codex, ecc.) che lavorano su questo repository.

## ⚠️ Regola obbligatoria: aggiorna `MEMORY.md`

`MEMORY.md` è la memoria condivisa del progetto: stato, decisioni, insidie, cose da fare.

- **Leggilo all'inizio** di ogni sessione, prima di modificare il codice.
- **Aggiornalo alla fine** di ogni sessione in cui hai cambiato qualcosa di rilevante:
  - **Stato attuale**: cosa funziona, cosa hai verificato davvero e cosa no.
  - **Decisioni di architettura**: ogni scelta nuova, con data assoluta e motivo.
  - **Lezioni apprese / insidie**: errori incontrati e come li hai risolti.
  - **Da fare**: spunta ciò che hai completato e aggiungi ciò che emerge.
- Scrivi date assolute (AAAA-MM-GG), sii conciso e non duplicare ciò che il codice o la
  cronologia git già dicono.
- Correggi o rimuovi le voci che diventano false. Non lasciare informazioni obsolete.

## Il progetto

**Fax Machine** è un'app di comunicazione in tempo reale scritta in Rust, basata su
**Matrix**. Ha un unico client per desktop, mobile e web.

Funzionalità:
- account creati solo dagli admin, senza registrazione libera;
- stanze con membri, chat e bacheca di post con commenti;
- una cartella file per stanza su storage S3-compatibile;
- videochiamate con condivisione schermo di più utenti contemporaneamente.

### Struttura

```
crates/shared/   DTO serde condivisi tra client e server
crates/server/   backend axum "fax-server"
  src/matrix/        integrazione Continuwuity: client.rs (sessione del bot, OpenID), rooms.rs
                     (membri, livelli, inviti, canali), admin.rs (comandi !admin), sync.rs (loop del bot)
  src/auth.rs        OpenID → JWT di sessione; estrattori AuthUser, RoomMember e Admin
  src/admin.rs       API gestione utenti (solo admin)
  src/files.rs       cartelle/file S3 con URL presigned + CORS bucket
  src/calls.rs       token LiveKit, uscita dalle chiamate di chi non è più membro
  src/tests.rs       prove degli handler con homeserver, S3 e LiveKit finti
crates/app/      client Dioxus 0.7 (desktop/mobile/web)
  src/matrix.rs      matrix-sdk: login, sync, timeline, stanze, bacheca
  src/api.rs         client HTTP del backend
  src/store.rs       stato globale (signals) e task di sync
  src/ui/            componenti (login, shell, room, chat, board, files, call, members, admin)
  assets/call.js     bridge livekit-client (window.faxCall)
deploy/          docker compose: produzione (docker-compose.yml + Caddy) e locale (docker-compose.local.yml)
```

### Componenti esterni

| Componente | Ruolo |
|---|---|
| Continuwuity | homeserver Matrix; si amministra solo dalla admin room, non ha Admin API HTTP |
| LiveKit | SFU per audio, video e condivisione schermo |
| RustFS | storage S3 (qualsiasi S3 compatibile va bene) |
| Caddy | reverse proxy TLS in produzione |

## Comandi

```bash
cargo build -p server && cargo test -p server                            # backend
cargo check -p app                                                       # client, nativo senza renderer
cargo check -p app --features web --target wasm32-unknown-unknown        # client web
cargo clippy -p server -p app                                            # deve restare a 0 warning
cargo fmt --all
```

L'ambiente di sviluppo locale (servizi docker, backend su `:8090`, web su `:8070`) è
descritto nella sezione «Sviluppo locale» del `README.md`.

Prima di dichiarare finito un lavoro sul client, verifica **sia** il target nativo **sia**
quello wasm: il codice deve compilare su entrambi.

## Convenzioni

- Testi UI, messaggi d'errore e commenti sono in **italiano**.
- Gli errori di matrix-sdk si convertono con `.mx()` (trait `Mx` in `crates/app/src/matrix.rs`),
  non con `?` diretto: su wasm gli errori non sono `Send`/`Sync`.
- Il codice specifico per piattaforma usa `#[cfg(target_arch = "wasm32")]` (vedi `persist.rs`, `files.rs`).
- Le funzioni amministrative del server passano dal bot e dai comandi `!admin`. Non
  esistono endpoint Synapse.
- Ogni endpoint che tocca una stanza prende l'estrattore `RoomMember` (non `Path` +
  `AuthUser`), e ogni endpoint di amministrazione `Admin`. I permessi dentro la stanza si
  leggono da `RoomPower` (`Homeserver::room_power`). Una rotta nuova va aggiunta alla tabella
  rotta × ruolo in `src/tests.rs`.
- Il lavoro che non deve fermarsi a metà se il client si disconnette va in `error::detached`.
- I comandi `!admin` con una password passano il parametro `secret` di `admin_command`.
- I percorsi dei file passano sempre da `clean_path` (protezione dal path traversal).
- Non salvare segreti nel repo. `deploy/local.env` contiene solo credenziali di sviluppo
  locale.
