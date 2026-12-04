# Memoria del progetto Fax Machine

Diario delle decisioni, dello stato e delle lezioni apprese. Va **aggiornato a fine di ogni
sessione di lavoro** (vedi `AGENTS.md`). Le voci più recenti vanno in cima a ogni sezione;
le date sono assolute (AAAA-MM-GG).

## Stato attuale (aggiornato 2026-12-03)

- Scheletro completo funzionante: workspace `shared` + `server` + `app`, deploy docker compose.
- Provato end-to-end in locale (web app in Chrome + API via curl), tutto OK:
  - login;
  - creazione utenti da admin (API e UI);
  - registrazione libera rifiutata;
  - chat in tempo reale;
  - bacheca con post e commenti;
  - cartelle, upload, elenco e download su S3;
  - controllo membri (403);
  - rifiuto del path traversal (400);
  - auto-join del bot;
  - LiveKit con due partecipanti e due condivisioni schermo contemporanee (test JS con
    tracce canvas).
- **Non ancora verificato**:
  - pulsanti camera, microfono e schermo dalla UI con dispositivi reali;
  - avvio dell'app desktop Linux (la build ora riesce: `.deb` prodotto da `scripts/build.sh linux`, 2026-12-03);
  - build mobile;
  - stanze E2EE;
  - download cliccato dalla UI (provato solo via curl).
- Nessun commit ancora: il repo git è inizializzato ma i file non sono tracciati.
- **Chat: markdown, file e menzioni** (2026-12-03), provato nella web app in Chrome:
  - autocompletamento `@` con Tab;
  - evento con `m.mentions` e `formatted_body` con pill `matrix.to`, controllato via API;
  - markdown, blocco di codice e link, con l'HTML grezzo mostrato come testo;
  - upload in `__chat` con rinomina `prova-2.png`;
  - immagine inline, audio WAV e video WebM riprodotti;
  - card per i file non media.
  Non provati: l'evidenziazione `mentioned` su un messaggio altrui e lo scadere
  dell'URL dopo 15 min.
- **Bacheca rifatta** (2026-12-03): composer con oggetto, Scrivi/Anteprima markdown,
  barra di formattazione (Ctrl+B/I/K, Ctrl+Invio pubblica), allegati da selettore o
  trascinamento caricati in `__posts/` alla pubblicazione, galleria media + card file nel
  post, ricerca (da 3 post in su), commenti markdown compressi oltre i 3 più recenti.
  Risolto il bug dei pulsanti fuori dal riquadro: la regola globale `.end { width: 1% }`
  (pensata per le tabelle) colpiva `.row.end`; ora è `.table .end`.
  Compila su nativo e wasm, clippy pulito. Provato nella web app (build release) in Chrome:
  formattazione da barra e Ctrl+B, anteprima, allegati (PNG + TXT) caricati in `__posts/`
  e mostrati nel post, commento markdown, focus su oggetto e su «Commenta».
  Non provati: trascinamento reale dei file, la ricerca (servono più di 2 post), la build
  desktop.
- **Chiamate in stile Discord** (2026-12-03), provate nel browser (build release web) con
  un secondo partecipante finto (token LiveKit di sviluppo + traccia canvas):
  - lobby con chi è già in chiamata;
  - griglia adattiva, spotlight automatico della condivisione schermo, pin con clic;
  - alzata di mano con coda e avvisi;
  - chat e lista persone nel pannello laterale;
  - la chiamata resta attiva cambiando scheda o stanza; pannello nella sidebar e
    «Torna alla chiamata»;
  - uscita pulita.
  Non provati: microfono e camera reali (si evita il prompt dei permessi), parlante
  evidenziato, layout mobile, build desktop.

- **Messaggi diretti** (2026-12-03), provati nella web app (build release) con l'utente
  di prova `dmtest` / `dmtestpassword1`:
  - rubrica dal dialog;
  - creazione del DM: `m.direct` contiene solo l'altra persona, l'invito ha
    `is_direct`, il bot entra;
  - messaggio inviato;
  - token di chiamata e lista file nel DM (via curl).
  Non provati: l'auto-accettazione dal lato di chi riceve (nella UI) e una chiamata vera
  in un DM. Al primo istante il DM appena creato compare come stanza normale («Empty
  Room») finché la sync non porta `m.direct`.

## Decisioni di architettura

- **2026-12-03 — `scripts/build.sh`** (richiesta dell'utente): build di rilascio per
  `all|linux|windows|mac|android|ios|web`, con un menu se lanciato senza argomenti.
  - Pacchetti in `dist/<piattaforma>/`; il sito web viene copiato anche in `deploy/web/`.
  - Un `dx bundle` per ogni tipo di pacchetto, così un formato rotto non fa perdere gli altri.
  - Controlla i prerequisiti per host e salta le piattaforme impossibili (mac/ios solo da
    macOS; Windows da Linux con mingw + `makensis`, solo NSIS).
  Provato su Linux: web ok (anche la copia in `deploy/web/`), `.deb` ok, AppImage fallito
  (vedi insidie); mac e ios saltati come previsto.
  Non provati: windows, android, ios, mac.
- **2026-12-03 — Allegati dei post**: il post porta `files: [ChatFile]` (stessa forma dei
  file in chat) nel contenuto di `it.faxmachine.board.post`; i file stanno in `__posts/`
  con rinomina `nome-2.ext` come in chat. Si caricano solo alla pubblicazione (in
  `spawn_forever`), così annullare non lascia file orfani. La formattazione del composer
  usa `document::eval` sulla textarea `#post-editor` e rilancia un evento `input`, così il
  signal resta allineato su web e webview.
- **2026-12-03 — Messaggi diretti in stile Discord** (richiesta dell'utente): chat e
  chiamata con una persona senza creare una stanza.
  - Un DM è una stanza Matrix con `is_direct: true` e preset `TrustedPrivateChat`, segnata
    in `m.direct`. Così chat, file e chiamate riusano tutto il resto senza modifiche al server.
  - Il bot di servizio va invitato **a parte**, dopo `create_room` (`matrix::open_dm`):
    se fosse nell'`invite` della richiesta, matrix-sdk lo metterebbe tra i destinatari in
    `m.direct`. Chi accetta, invece, lo trova comunque tra i destinatari (`set_is_direct`
    prende tutti i membri attivi), quindi `dm_partner` esclude sempre il bot.
  - `open_dm` riusa un DM esistente con la stessa persona. Non usa `get_dm_room` di
    matrix-sdk, che vuole esattamente un destinatario (il bot lo impedisce).
  - Gli inviti DM da utenti dello stesso server si accettano da soli (nel ricevitore di
    `Store::start`), come su Discord. Quelli da altri server mostrano la schermata di invito.
  - UI: sezione «Messaggi diretti» nella sidebar con avatar tondo; dialog «Nuovo
    messaggio» con la rubrica del server oppure un MXID scritto per intero; pulsante
    messaggio nella scheda Membri. Nel DM ci sono solo le schede Chat, File e Chiamata.
  - Rubrica: `GET /api/users`, per ogni utente autenticato, riusa `!admin users list` e
    nasconde il flag admin. Serve perché la `user_directory/search` di Continuwuity
    mostra solo chi condivide già una stanza, quindi un utente nuovo non troverebbe
    nessuno. Se il backend non risponde, il client ripiega sulla directory Matrix.
  - Niente DM di gruppo per ora.

- **2026-12-03 — Riapertura dell'ultima stanza** (richiesta dell'utente):
  - la stanza selezionata si salva a ogni cambio in `persist` (`last-room`: file
    `last-room.json` sul nativo, localStorage `fax-machine.last-room` sul web), insieme
    all'MXID;
  - `Store::start` la riapre solo per lo stesso utente e solo se la stanza non è
    `Left`/`Banned`;
  - il logout non la cancella;
  - se la stanza non è ancora nello store locale (primo login) si seleziona comunque:
    `RoomView` mostra «sincronizzazione in corso» finché non arriva.
  Compila (nativo e wasm, 2026-12-03); non ancora provato nell'app.

- **2026-12-03 — Palette viola** (richiesta dell'utente): il primario passa da blue-600 a
  `#5f0082` (hover `#4a0066`). In scuro il primario è `#7b1fa8`, un po' più chiaro per
  staccare dal fondo. Nuovo token `--primary-text` (`#5f0082` / `#c79bf0`) per il primario
  usato come colore del testo (link, hover, icone): in scuro `--primary` sarebbe illeggibile.
  Logo e bagliore del login usano gradienti sullo stesso viola.
- **2026-12-03 — Markdown in chat**: si renderizza il `body` (sorgente markdown) con
  `pulldown-cmark` in `crates/app/src/markdown.rs`, non il `formatted_body` HTML di altri
  client. Così l'output è sicuro per costruzione:
  - l'HTML grezzo diventa testo;
  - i link ammettono solo `http`, `https` e `mailto`;
  - le immagini markdown diventano link;
  - un a capo singolo diventa `<br>`.
  Nessun syntax highlighting: blocchi di codice monospace con etichetta della lingua.
- **2026-12-03 — File in chat**: si caricano nella cartella S3 della stanza sotto
  `__chat/`. Un nome già presente diventa `nome-2.ext`. In chat si invia un
  `m.room.message` `m.text` (testo di ripiego per gli altri client) con il campo custom
  `it.faxmachine.file { path, name, size, mimetype }`. Immagini, video e audio si
  riproducono inline con un URL presigned `?inline=true`, che il server firma con
  `Content-Disposition: inline`. Se il media dà errore (URL scaduto dopo 15 min), il client
  chiede un nuovo URL una volta sola.
- **2026-12-03 — Menzioni**: nel composer `@` apre l'autocompletamento dei membri e
  inserisce `@localpart`. All'invio i `@localpart` dei membri diventano `m.mentions.user_ids`
  e, nel `formatted_body`, link `https://matrix.to/#/<mxid>` (pill per Element).
  Nel rendering vengono evidenziati, e il messaggio che menziona l'utente corrente ha la
  classe `mentioned`.

- **2026-12-03 — Redesign grafico in stile Preline UI** (richiesta dell'utente), in CSS puro
  senza build Tailwind:
  - token CSS in `assets/main.css` (gray in chiaro, neutral in scuro; primario: vedi la
    voce «Palette viola»); i vecchi `--bg/--panel/--card/--accent` restano come alias;
  - tema scuro con la classe `dark` su `<html>`, gestita da `assets/theme.js`
    (`window.faxTheme`, preferenza in localStorage, altrimenti quella di sistema);
  - icone SVG in stile Lucide e avatar con iniziali in `crates/app/src/ui/icons.rs`;
    niente emoji nella UI;
  - `ui::EmptyState`, `format_day`/`day_of` (separatori dei giorni in chat) e `format_ts`
    in ora locale sul web (in UTC sul nativo);
  - nessun font esterno (privacy): si usa Inter se è installato, altrimenti il font di
    sistema.
- **2026-12-03 — Homeserver: Continuwuity** (richiesta esplicita dell'utente), non Synapse.
  Conseguenza: niente Admin API HTTP. Il backend usa l'account di servizio `@fax-bot`
  (admin del server) che:
  - invia comandi `!admin users create|make-user-admin|deactivate|list` nella admin room
    `#admins:<server>` e ne legge la risposta testuale;
  - verifica i membri delle stanze con `/joined_members`, quindi deve essere nella stanza;
  - accetta solo gli inviti di utenti locali.
- **2026-12-03 — Admin dell'app = membri della admin room** di Continuwuity.
- **2026-12-03 — Identità verso il backend**: OpenID token Matrix →
  `/_matrix/federation/v1/openid/userinfo` → JWT HS256 del backend (1 h). Il client non
  invia mai il proprio access token Matrix al backend.
- **2026-12-03 — UI: Dioxus 0.7** (unico codice per desktop, mobile e web).
  **matrix-sdk 0.20** (toolchain stable 1.100).
- **2026-12-03 — Aggiornamento dipendenze**: reqwest 0.13 (feature `rustls` + `query`,
  che ora è opt-in), jsonwebtoken 12 (backend `aws_lc_rs`; `EncodingKey`/`DecodingKey::from_secret`
  ora restituiscono `Result`), tower-http 0.7. I crate ereditano `license` dal workspace.
- **2026-12-03 — Bacheca** = eventi custom nella stanza Matrix:
  - post: `it.faxmachine.board.post` (`title`, `body`);
  - commenti: `it.faxmachine.board.comment` con
    `m.relates_to { rel_type: "it.faxmachine.comment", event_id }`.
- **2026-12-03 — File**:
  - S3 sotto `rooms/<room_id url-encoded>/<path>`; le cartelle sono marker `.keep`;
  - upload e download diretti client↔S3 con URL presigned, firmate con
    `S3_PUBLIC_ENDPOINT`;
  - le chiavi risultano doppiamente codificate (`%2521…`), ma in modo coerente: non è un
    bug.
- **2026-12-03 — Chiamate**:
  - SFU LiveKit; il token è firmato dal backend (stanza LiveKit = room_id Matrix,
    identità `mxid|nanos`);
  - media via `livekit-client` JS nella webview (`crates/app/assets/call.js`, oggetto
    `window.faxCall`);
  - niente eventi MatrixRTC, quindi non interopera con Element Call.
- **2026-12-03 — Chiamata globale, non legata alla vista** (come Discord):
  - lo stato è in `Store::call` (`ui/call.rs`: `CallSession`);
  - `call.js` possiede lo stage (griglia dei video): lo aggancia al segnaposto
    `#fax-call-slot` con `mount` e lo parcheggia in un div nascosto con `unmount`;
  - l'audio vive in un contenitore separato, quindi si sente ovunque;
  - lo stato del media arriva a Rust con `faxCall.subscribe` + `dioxus.send`, ascoltato
    da un task `spawn_forever` con un contatore di generazione contro i task vecchi.
- **2026-12-03 — Mano alzata = attributo LiveKit** `hand` (timestamp in ms, vuoto se
  abbassata), non un messaggio dati: così chi entra dopo la vede. Serve
  `canUpdateOwnMetadata` nel token.
- **2026-12-03 — `GET /api/rooms/{id}/call-participants`**: chiede a LiveKit
  `RoomService/ListParticipants` (JWT con `roomAdmin`) gli MXID già in chiamata, per la
  lobby. Usa `LIVEKIT_API_URL` (in produzione `http://livekit:7880`; di default
  `LIVEKIT_URL` con `ws`→`http`). Se LiveKit non risponde, la lista è vuota.
- **2026-12-03 — Storage S3: RustFS** (`rustfs/rustfs`), perché `minio/minio` e
  `quay.io/minio/minio` non sono più scaricabili.

## Lezioni apprese / insidie

- **Chiamate nel desktop Linux: «LiveKit doesn't seem to be supported on this browser»**
  (2026-12-04). Le cause sono due:
  - WebKitGTK tiene spento WebRTC e nega i permessi media che nessuno gestisce, e wry non
    fa nulla. `crates/app/src/webview.rs` (solo con `desktop` su Linux) accende
    `enable-webrtc`/`enable-media-stream` e concede le `UserMediaPermissionRequest`;
  - anche con WebRTC acceso, `RTCPeerConnection` resta `undefined` se manca il plugin
    GStreamer `nice` (pacchetto `gstreamer1.0-nice`). Ora è tra le `depends` del `.deb`
    in `Dioxus.toml`.
  Verificato con una webview WebKit2 4.1 di prova: senza il setting non ci sono API
  media; con il setting arrivano `getUserMedia`/`getDisplayMedia` ma non
  `RTCPeerConnection` (manca `nice`).
  Non ancora provati nell'app: la chiamata dopo l'installazione di `gstreamer1.0-nice` e
  la condivisione schermo (portale xdg).

- **AppImage: `linuxdeploy` si blocca sui symlink rotti nel `PATH`** (2026-12-03): sulla
  macchina di sviluppo `/usr/local/bin/kitty -> kitty` (punta a se stesso) dà «Too many
  levels of symbolic links». Il `.deb` non ne risente.
- **CSS: niente classi di utilità globali con effetti di layout** (2026-12-03): `.end` aveva
  `width: 1%` per le celle di tabella e rompeva ogni `.row.end`. Limitare queste regole al
  contesto (`.table .end`).
- **Dioxus: `autofocus` non funziona sugli elementi montati dopo il caricamento** (2026-12-03):
  usare `onmounted` + `MountedData::set_focus(true)` (vedi `ui/board.rs`).
- **CSS: le regole globali `input:not(…):not(…):not(…)` hanno specificità (0,3,1)**: una
  singola classe non basta a sovrascriverle (vedi la reset del composer in `main.css`).
- **Dioxus 0.7: `DragEvent::files()`** richiede `use dioxus::html::HasFileData`
  (`dioxus::dioxus_html` non esiste come percorso).

- **`user_directory/search` di Continuwuity restituisce anche `@conduit:<server>`**,
  l'utente interno del server: va filtrato (`matrix::search_users`).

- **Dioxus: i task `spawn` di un componente muoiono quando si smonta.** Entrare in
  chiamata smonta la lobby, e questo cancellava la connessione a metà. Il lavoro che
  cambia vista va in `spawn_forever`. Per lo stesso motivo `leave_call` chiude prima il
  media e poi azzera lo stato.
- **`rsx!`: `if c { "a" } else { "b" }` passato a una prop `&'static str` diventa
  `String`** ed è un errore di tipo. Usare un'espressione normale (`pick(c, "a", "b")`
  in `ui/call.rs`).
- **`EvalError` di Dioxus**: `Display` perde il messaggio JS. Bisogna fare match su
  `Communication(s)` / `InvalidJs(s)` (vedi `js_message` in `ui/call.rs`).
- **LiveKit locale**: se cambia l'IP LAN della macchina, ICE fallisce ("could not
  establish pc connection"). Ricreare il container con
  `LIVEKIT_NODE_IP=<nuovo IP> docker compose -p fax-machine-local -f docker-compose.local.yml up -d livekit`.
- **`dx serve` in debug produce un wasm di circa 370 MB**: il browser ci mette decine di
  secondi a caricarlo e a volte si blocca. Per provare la UI conviene
  `CARGO_TARGET_DIR=<altra dir> dx build --platform web --release` e servire `public/`
  con `python3 -m http.server`. Così non si interferisce con il `dx serve` condiviso.

- **Più sessioni Claude in parallelo sullo stesso albero** (2026-12-03): con gli script che
  leggono e riscrivono un file intero (es. `main.css`) si perdono le modifiche altrui.
  Coordinarsi prima su chi possiede quale file e usare modifiche mirate.
  Anche `cargo fmt --all` riscrive i file degli altri: meglio `rustfmt` solo sui propri.
  Per le prove usare istanze proprie su altre porte (es. backend `BIND_ADDR=127.0.0.1:8092`,
  `dx serve --port 8072`) invece di riavviare i processi condivisi.
- **Dioxus rsx**: un `if/else` usato come valore di una prop `&'static str` (es.
  `Icon { name: if x {..} else {..} }`) viene trattato come stringa formattata e dà
  `expected &str, found String`. Calcolare il valore in una variabile prima di `rsx!`.
- **CORS S3**: RustFS non risponde CORS di default. Il backend applica `PutBucketCors` in
  `Storage::ensure_bucket` (`S3_CORS_ORIGINS`, default `*`). Senza, l'upload dal browser
  fallisce con "Failed to fetch".
- **LiveKit in locale**:
  - `use_external_ip: true` blocca l'avvio (STUN), quindi si usa
    `deploy/livekit.local.yaml`;
  - Chrome scarta i candidati ICE `127.0.0.1` ("could not establish pc connection"):
    va avviato con `LIVEKIT_NODE_IP=<IP LAN>`.
- **Bootstrap Continuwuity**:
  - `CONTINUWUITY_ADMIN_EXECUTE` (array di comandi) +
    `CONTINUWUITY_ADMIN_EXECUTE_ERRORS_IGNORE=true` creano bot e admin all'avvio;
  - il primo utente creato entra da solo nella admin room.
- **Le password create via comando admin non possono contenere spazi**: il backend lo
  valida.
- **matrix-sdk su wasm**:
  - gli errori non sono `Send`/`Sync`, quindi non si convertono in `anyhow` con `?`: usare
    il trait `Mx` (`.mx()`) in `crates/app/src/matrix.rs`;
  - `getrandom` 0.3 (ancora nell'albero tramite altri crate) richiede
    `--cfg getrandom_backend="wasm_js"` (vedi `.cargo/config.toml`); la 0.2 la feature `js`
    (dipendenza `getrandom02`). La 0.4, usata da matrix-sdk 0.20, ha già `wasm_js`
    attivata dalle dipendenze.
- **Dioxus 0.7**: `Task` e `spawn_forever` vanno importati da `dioxus::core`. I task di
  sync vanno avviati con `spawn_forever`, così sopravvivono allo smontaggio del componente
  di login.
- **La versione di `dx` deve coincidere con quella del crate `dioxus` nel `Cargo.lock`**,
  altrimenti `dx serve` dice «dx and dioxus versions are incompatible». Il CLI a volte esce
  prima della libreria (2026-12-03: dioxus-cli 0.7.11, ma dioxus fermo a 0.7.10). Installato
  `dx` 0.7.10 in `~/.cargo/bin/dx`: `cargo binstall dioxus-cli@<versione> --force`.
  - La porta 8080 è occupata sulla macchina di sviluppo: backend su 8090, web su 8070.
- **Tool del browser**: il tool di upload file di Chrome a volte non scatena `change`;
  in alternativa si imposta `input.files` con un `DataTransfer` e si invia l'evento a mano.
- **Shell**: non usare `pkill -f "<pattern>"` se il pattern compare nel comando stesso,
  perché termina la shell. Usare `kill $(pgrep -x fax-server)`.

## Da fare / idee

- [ ] Primo commit.
- [ ] Verificare il redesign su desktop e mobile (provato solo sul web) e il tema scuro
      nella webview.
- [ ] Prova reale di camera e condivisione schermo dalla UI con due browser.
- [ ] Chiamate: provare microfono e camera reali, il bordo di chi parla e il layout mobile.
      Idee:
      - scelta dei dispositivi (microfono, camera, uscita audio);
      - scorciatoie da tastiera (es. Ctrl+D per il microfono);
      - suoni di entrata e uscita;
      - indicatore «chiamata attiva» nella lista stanze, con polling o webhook LiveKit;
      - reazioni emoji.
- [ ] Media nativi con il crate `livekit` (Rust) per Linux desktop, Android e iOS, dove la
      webview non supporta bene WebRTC o `getDisplayMedia`.
- [ ] Eventi MatrixRTC (`org.matrix.msc3401.call.member`) per interoperare con Element Call.
- [ ] Parsing delle risposte `!admin` più robusto (oggi è euristico, in
      `crates/server/src/homeserver.rs`).
- [ ] Notifiche push, paginazione infinita della chat, verifica dei dispositivi E2EE.
- [ ] Chat: possibili aggiunte: syntax highlighting, `@room`, notifica delle menzioni,
      anteprime file nella tab File.
- [ ] `Dockerfile` per il client web e pipeline CI.
