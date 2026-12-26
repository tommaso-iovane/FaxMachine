# Memoria del progetto Fax Machine

Stato, decisioni, insidie e cose da fare. Va aggiornato a fine sessione (vedi `AGENTS.md`).

**Come tenerlo corto**: niente cronaca delle sessioni né elenchi di ciò che è stato verificato
(c'è la cronologia git). Una voce = 1-3 righe con il *perché*. Le voci superate si riscrivono
o si cancellano; le prove mancanti vanno solo in «Da provare»; i punti fatti si tolgono.

## Stato attuale (2026-12-22, versione 0.4.5)

- App completa e in produzione: login, amministrazione utenti, stanze con canali testuali e
  vocali, ruoli, DM, chat, bacheca, file, chiamate con schermo condiviso, impostazioni,
  aggiornamento automatico.
- Verificata soprattutto sul **web** (Chrome headless). Il desktop Linux è provato in parte
  (chiamate native, AppImage); Windows, macOS e Android quasi solo compilati. iOS mai provato.
- Produzione su VPS con `docker-compose.prod.yml` e `scripts/deploy.sh`. Hardening SSH applicato
  (riferito dall'utente). **Il repo è pubblico**: qui non si scrivono indirizzi, utenti o stato
  di sicurezza del server; nomi e segreti stanno in `prod.env`, solo sul server.

## Decisioni di architettura

### Server e identità
- **Continuwuity**, non Synapse (scelta dell'utente, 2026-12-03): niente Admin API HTTP. Il bot
  `@fax-bot` manda comandi `!admin` nella admin room e ne legge le risposte (`admin_reply.rs`,
  abbinate con `m.in_reply_to`). Il bot deve essere in ogni stanza per verificarne i membri.
- **Admin dell'app = membri della admin room**. L'estrattore `Admin` la ricontrolla a ogni richiesta,
  altrimenti un admin revocato avrebbe poteri fino alla scadenza del JWT.
- **Identità**: token OpenID Matrix → JWT del backend (1 h). L'access token Matrix non arriva mai
  al backend.
- **Rubrica** `GET /api/users` via `!admin users list`: la directory di Continuwuity mostra solo
  chi condivide già una stanza.
- **Link d'invito** stateless: JWT firmato con `JWT_SECRET`, non revocabili singolarmente. Valgono
  finché chi li ha creati è membro e può invitare (livello `invite` della stanza); chi è stato
  espulso dopo l'emissione non rientra (2026-12-22).
- **Uscite** (2026-12-22): il bot le vede nella sync e toglie l'utente da chiamata e canali della
  stanza, solo se il canale ha `m.space.parent` verso di essa. LiveKit non revoca i token: durano
  10 minuti (li rinnova lui a chi è collegato) e un controllo periodico toglie i non membri.
- **Cache del backend**: rubrica 60 s (il pannello admin rilegge sempre), membri 5 s invalidati dalla
  sync; il ruolo di admin mai in cache.
- **Sessioni revocate** (2026-12-22) dopo reset della password o disattivazione: elenco in memoria
  confrontato con `iat` del JWT. Limiti per utente in `limits.rs`; `MAX_FILE_MB` e `ROOM_QUOTA_MB`
  nel compose (quota spenta finché non la si sceglie).
- **Password nei comandi `!admin`**: comando e risposta vengono redatti subito dopo.
- **Anteprime dei link** lato server con anti-SSRF (solo IP pubblici, controllo a ogni
  redirect). Le immagini le carica il client con `no-referrer`; SVG esclusi.
- **GIF da KLIPY** via proxy (chiave solo sul server, `customer_id` = hash salato dell'MXID).
  «Search KLIPY» resta in inglese per obbligo di attribuzione. Errori reqwest `without_url()`:
  l'URL contiene la chiave.
- **Comandi AI con Puter** via proxy (2026-12-23), non con `puter.js`: nella pagina leggerebbe la
  sessione Matrix e chiede un popup di login a ogni utente. `ai.rs` fa la stessa chiamata dell'SDK
  (`/drivers/call`, non documentata come API HTTP: può cambiare). Paga l'account del token.
  Errori (2026-12-26): il motivo preciso può stare in `errorCode` con `code: "bad_request"`; il
  `message` di Puter va solo nei log, all'utente una causa comprensibile (`ApiError::Service`).
- **Continuwuity**: presenza federata spenta, locale attiva (idle 300 s, offline 120 s).
  Compressione RocksDB da scegliere prima del primo avvio.

### Stanze, canali, ruoli
- **Canale = stanza figlia** (`m.space.child`/`m.space.parent`, join `restricted`); «General» è la
  stanza stessa. Chat e bacheca sono del canale; file e membri della stanza. Lo crea il bot,
  così l'autore non ne diventa creatore intoccabile (v12); il client scrive `m.space.child`
  perché il bot non ha potere nella stanza. I client entrano da soli nei canali mancanti.
- **Canale vocale** = `"it.faxmachine.kind": "voice"` in `m.space.child`; la chiamata è quella
  della stanza del canale. Il clic apre l'anteprima e chiede conferma (`JoinVoiceDialog`).
  Nessun avviso di chiamata.
- **Ruoli = power level** (`shared::*_POWER`): Proprietario 100, Moderatore 50, Membro 0, Ospite
  −10. Gli ospiti scrivono e commentano ma non pubblicano post, invitano o creano canali.
- **DM** = stanza `is_direct` in `m.direct`; niente DM di gruppo. Il bot va invitato *dopo*
  `create_room`, altrimenti finisce in `m.direct`; `dm_partner` lo esclude sempre. Non usare
  `get_dm_room` dell'SDK (vuole un solo destinatario). Inviti DM locali accettati da soli.
- **Fissa/archivia** = tag `m.favourite` e `it.faxmachine.archived`.
- **Post non letti**: `ts` in account data `it.faxmachine.board_read`. Se manca, una stanza vale
  «letta fino a ora», un canale 0.

### Chat, bacheca, file
- **Permessi sui file** (2026-12-22): gli ospiti caricano solo in `__chat/`; gli allegati di chat e
  bacheca li eliminano solo i moderatori. Percorsi `{16 hex}-{nome}`: per riprendere un upload
  interrotto il client riusa lo stesso percorso (`attachment_path`).
- **Anteprime dei link** solo nelle stanze sicuramente non cifrate: l'URL passa dal server.
- **Eventi custom**: `it.faxmachine.board.post`, `it.faxmachine.board.comment`
  (`rel_type: it.faxmachine.comment`), `it.faxmachine.file` e `it.faxmachine.gif` dentro `m.text`
  (così gli altri client leggono il testo), bio nel campo di profilo `it.faxmachine.bio`.
- **Markdown** dal `body` con `pulldown-cmark`, mai dal `formatted_body` altrui: HTML mostrato
  come testo, link solo http/https/mailto.
- **Messaggi di chat dalla `SendQueue`** dell'SDK; la chiave della riga è il txn, così non si
  ricrea alla conferma. La bacheca usa ancora `send_raw_retry`.
- **Comandi `/`** (2026-12-23) in `ui/commands.rs`, eseguiti dal client. Un comando sconosciuto è un
  errore, `//` invia il testo. Il dado è un messaggio normale: si può falsificare. `/say`
  passa dalla soundboard (`say: true` = fino a 30 s) e lascia gli MP3 in `__chat/.say/`.
- **Risposte** solo con `m.in_reply_to` e solo per i messaggi di testo.
- **Cronologia** in cache nello store dell'SDK (ultima pagina, mai per stanze cifrate o di
  cifratura ignota; scartata se non si sovrappone alla nuova) e precaricata in memoria
  (`Store::ensure_history`). Paginazione col token `end`.
- **Ricerca**: messaggi via `/search`; bacheca solo lato client (i tipi custom non sono indicizzati).
- **S3 (RustFS**, perché le immagini MinIO non si scaricano più): chiavi
  `rooms/<room_id codificato>/<path>`, cartelle = marker `.keep`. La doppia codifica `%2521` è
  voluta. Trasferimenti diretti con URL presigned (`S3_PUBLIC_ENDPOINT`). Il tipo dei file aperti nel
  browser lo decide il server dall'estensione; ciò che non è un media o un PDF si scarica.
- **Cartelle riservate**: `__chat/`, `__posts/`, `__soundboard/`, `.thumbs/` (le voci che iniziano
  con `.` sono nascoste). In `__chat/` e `__posts/` niente rinomina né
  sovrascrittura: i messaggi puntano ai percorsi (`{id di 16 hex}-{nome}`, l'id non si mostra).
- **Upload multipart** sopra 16 MiB, ripresi senza stato nel client (ETag = MD5 della parte).
- **URL inline** firmati dall'inizio dell'ora con `response-cache-control` fisso: ogni parametro
  firmato fa parte dell'URL, e se varia la cache del browser non serve.
- **Media senza salti di layout**: `w`/`h` in `ChatFile`, riquadro a dimensione fissa.
- **Avatar** Matrix come `data:` URL (i media richiedono autenticazione).
- **Lightbox, menu immagini e dialoghi globali nella shell**: dentro una riga della chat un
  `position: fixed` resta chiuso nella riga.

### Chiamate
- **LiveKit**: stanza = room_id Matrix, identità `mxid|nanos`, niente MatrixRTC. Media con
  `livekit-client` (`call.js`), tranne sul **desktop Linux** che usa il crate `livekit` (`src/rtc/`)
  perché la WebKitGTK di Ubuntu è compilata senza WebRTC.
- **Nativo Linux**: attore in un thread con runtime proprio; video alla webview come MJPEG da un
  server HTTP locale con segreto nell'URL, codificato alla misura del riquadro e solo se
  visibile. Dispositivi audio identificati per *nome*. Niente feature `glib-main-loop`.
  La UI passa da `ui::call::backend`.
- **Chiamata globale**: stato in `Store::call`; `call.js` possiede lo stage e lo aggancia o
  parcheggia, quindi la chiamata sopravvive al cambio di vista.
- **Mano alzata e badge HD** = attributi del partecipante (li vede anche chi entra dopo).
- **Chi parla** = volume misurato in locale (RMS 0,02, tenuta 400 ms).
- **Qualità**: camera 720p30 2,5 Mbps con strati 180p/540p. HD opt-in a ogni chiamata, mai salvato
  (scelta dell'utente); cambiarlo ripubblica la traccia. Schermo HD in VP8: con VP9
  livekit-client pubblica un solo strato SVC. Schermo: «Fluida» o «Testo nitido».
- **Avvisi MSC4075** (`rtc.notification`): `ring` nei DM e per gli inviti (con `m.mentions`),
  `notification` nelle stanze.
- **Effetti webcam**: MediaPipe sul web; `tract-tflite` in nativo con lo stesso modello, gli
  ultimi operatori calcolati a mano (`rtc/effects.rs`).
- **Rimozione del rumore** RNNoise (predefinita) o GTCRN in AudioWorklet. Manca sul desktop Linux
  nativo: l'ADM di libwebrtc non offre un punto dove inserirla (servirebbero
  `NativeAudioSource` + cpal + `nnnoiseless`).
- **Volume per persona fino al 200%** via GainNode e un secondo `<audio data-boost>`; quello di
  LiveKit resta in riproduzione ma muto, perché Chrome lo richiede.
- **Un `<audio>` da non sentire ha `volume = 0` *e* `muted`** (`setElementVolume`, 2026-12-26):
  livekit-client chiama `startAudio` a ogni accensione del microfono e toglie `muted` a tutti; con il
  solo muto, oltre il 100% si sentivano originale e copia (eco).
- **Audio della chiamata spento** (`deaf`, Ctrl+Maiusc+D, 2026-12-26): solo per la chiamata in corso,
  non tocca il microfono e zittisce anche la soundboard degli altri.
- **Suoni delle azioni** (`faxSound.cue`): li decide `cues()` confrontando due `MediaState`, uno per
  aggiornamento; niente suoni durante una riconnessione.
- **«Silenzia per tutti»**: `MutePublishedTrack`, potere ≥ 50 e maggiore di quello del bersaglio.
- **Soundboard**: messaggi dati LiveKit, ognuno suona da sé; MP3 ≤ 10 s e ≤ 1 MB. Un suono lo
  modificano solo chi l'ha caricato e i proprietari della stanza, non i moderatori (richiesta
  dell'utente, 2026-12-26). Chi l'ha caricato sta nella chiave di un oggetto vuoto,
  `__soundboard/.owners/<file>/<mxid>`, scritto dal server: i metadati S3 li dovrebbe mandare il
  client. I suoni più vecchi non ce l'hanno: solo i proprietari.
- **Porte UDP LiveKit 50000-50040** in produzione (limite del provider: 40 porte).

### Client e interfaccia
- **Dioxus 0.7 + matrix-sdk 0.20**, unico codice per tutte le piattaforme.
- **Sync** con loop proprio (`run_sync`): quello dell'SDK termina al primo errore. Se cambia il
  filtro, cambiarne il nome (`fax-machine-sync-v2`).
- **Asset di terze parti inclusi** in `assets/vendor/`, niente CDN. Suoni sintetizzati con WebAudio.
- **Stile** (redesign 2026-12-19): CSS puro, brand viola, niente emoji nella UI, font incorporati
  come data URI (servono offline e dx potrebbe non riscrivere gli `url()`). `.sidebar`
  ridefinisce i token con `--side-*`; i popup aperti da lì li riportano a `--root-*`.
- **Tavolozze** in `theme.js`: `vars()` scrive le variabili inline su `<html>`. Per aggiungerne una
  basta una voce in `PRESETS`. Sopra il primario usare `--on-primary`, come testo `--primary-text`.
- **Preferenze** di chiamata, suoni, tema e scorciatoie per dispositivo, non sincronizzate.
- **Verifica SAS** solo tra le proprie sessioni. Firma incrociata creata solo con
  `bootstrap_cross_signing_if_needed`: un reset renderebbe non verificate tutte le sessioni.
- **Finestra senza decorazioni** su Linux/Windows (`titlebar.rs`, con maniglie di
  ridimensionamento proprie); su macOS barra nativa trasparente e menu globale (serve a Cmd+C/V).

### Pacchetti, release, deploy
- **Linux: solo Debian 12+ e Ubuntu 22.04+** (scelta dell'utente). Quando passeranno a OpenSSL 4,
  rivedere la dipendenza `libssl3` di `.deb` e AppRun.
- **I pacchetti installano le dipendenze**: `.deb` con `dpkg-shlibdeps` (in `Dioxus.toml` solo ciò che
  si apre con dlopen); AppImage senza GTK/WebKit, con `AppRun` che usa apt col consenso
  dell'utente e runtime statico; Windows solo NSIS con CRT statico e bootstrapper WebView2.
- **Release** (`release.yml`): parte quando cambia la versione in `Cargo.toml` su main; rifiuta
  versioni più basse dell'ultimo tag. Esce in bozza; `create-release.sh` alza la versione, aspetta
  la CI e chiama `sign-release.sh`. Firma in locale per scelta dell'utente (2026-12-22): con la
  chiave su GitHub basterebbe rubare l'account. L'APK è di
  release ma firmato con la solita debug.keystore (con chiavi diverse non si aggiorna), nel job
  `sign-android`, l'unico che vede il secret `ANDROID_DEBUG_KEYSTORE`. `versionCode` lo calcola
  `build.sh`.
- **macOS facoltativo nella release** (scelta dell'utente, 2026-12-23): i runner a volte mancano. Il job
  `packages` guarda gli artifact, non l'esito di `build` (senza runner il job risulta annullato).
  Se resta in coda: annullare la run e rilanciarla senza la spunta «mac».
- **CI**: action fissate al commit; per aggiornarle si cambia lo SHA e il commento con la versione.
- **Updater** (`update.rs`): prende la versione più alta, non la «latest» di GitHub; installa solo i
  pacchetti elencati in `release.json`, firmato con minisign fuori da GitHub
  (`scripts/sign-release.sh`, chiavi pubbliche in `crates/app/release-keys.txt`). Errori visibili in Impostazioni → Versione. `FAX_UPDATE=1` lo forza in debug.
- **Deploy**: immagini costruite in locale e inviate via ssh (il server è troppo piccolo per
  compilare); `--rollback` usa le immagini `:previous`.
- **File su un host separato** (`S3_HOST`, 2026-12-22): stessa origine dell'app = sessione leggibile da
  un file aperto nel browser. In `prod` è facoltativo (2026-12-23): senza, i file passano da
  `RTC_HOST`, mai da `APP_HOST`. Servizi esterni fissati a tag e digest, federazione spenta, Caddy
  nostro (`Dockerfile.caddy`) perché Continuwuity non limita i login. Procedure in
  `deploy/OPERAZIONI.md`.

## Insidie

### Dioxus
- I task `spawn` muoiono allo smontaggio (menu, lobby, voci che cambiano sezione), senza errori.
  Per lavoro che chiude o cambia la vista usare `spawn_forever` (da `dioxus::core`).
- In `rsx!`, `if c { "a" } else { "b" }` come prop `&'static str` diventa `String`: calcolarlo fuori.
- Liste: `key` sulla radice del `for`, non dentro un `if let`. Chiavi duplicate = panic in debug:
  deduplicare quelle che vengono da fuori (es. `enumerateDevices`).
- `autofocus` non funziona sugli elementi montati dopo: `onmounted` + `set_focus(true)`.
- `EvalError`: `Display` perde il messaggio JS, fare match su `Communication`/`InvalidJs`.
- `DragEvent::files()` richiede `use dioxus::html::HasFileData`.
- Dopo `join_call`, `Store::call` non è ancora impostato: usare `focus_room_call`.
- CSS e tema nell'`<head>` (`with_static_head`, `with_custom_head`), altrimenti c'è un flash senza stile.
- `dx` deve avere la versione del crate `dioxus` nel `Cargo.lock` (0.7.10):
  `cargo binstall dioxus-cli@<versione> --force`.
- `dx serve`: dopo un cambio di markup, o se resta su «being rebuilt», riavviarlo.

### Matrix e wasm
- Su wasm l'SDK non riprova e non ha timeout: usare `matrix_sdk::timeout` e `matrix_sdk::sleep`.
  Errori non `Send`: `.mx()`.
- `chrono::Local::now()` non va su wasm: l'ora locale la dà la pagina.
- Stanze v12: i creatori non compaiono in `power_levels.users` (`matrix::rooms::RoomPower`).
- Continuwuity (26.11) ignora `types` nel filtro della timeline di `/sync`; con la timeline troncata
  le uscite arrivano in `state`. Un secondo `force-demote` sullo stesso utente è un errore.
- Continuwuity risponde 200 `{}` al profilo di utenti inesistenti. Password create da comando
  admin senza spazi. Filtrare l'utente interno `@conduit:<server>`.
- Dopo un ricaricamento web la prima sync può tardare 10-15 s (probabile lock di IndexedDB,
  non indagato).

### CSS e DOM
- `animation-fill-mode: both` su transform/opacity crea uno stacking context permanente e annulla i
  `transform` statici: usare `backwards` e la proprietà `translate`.
- Le bolle si adattano al contenuto: le larghezze in % collassano. Larghezza fissa +
  `max-width: 100%`, oppure unità `cqi`.
- Niente classi generiche con effetti di layout (`.end`, `.invite` hanno già fatto danni).
  Le regole `input:not(…)` globali hanno specificità alta.
- `position: sticky` si ferma dentro il padding del contenitore: serve un `top` negativo.
- Spostare nel DOM l'elemento a schermo intero lo fa uscire: `render()` riordina solo se serve.

### Piattaforme
- **rustls**: con `desktop` ci sono due provider crypto; `main` deve installare `aws_lc_rs`,
  altrimenti le chiamate `wss://` vanno in panic (con `ws://` in locale non si vede).
- **Mai `Room::get_stats()` in nativo**: un panic in una callback C++ abortiva il processo (visto con
  libwebrtc 0.4.2, non ricontrollato con la 0.5). Per questo il ping manca sul nativo.
- **WebKitGTK**: permessi media e notifiche vanno concessi in `webview.rs`; le immagini incollate si
  leggono dagli appunti GTK (su Wayland solo con la finestra a fuoco).
- **AppImage**: non includere WebKit/GLib senza i loro helper (finestra bianca). Per provarlo
  avviare il file, non `AppRun`. `linuxdeploy` si blocca sui symlink rotti nel `PATH`.
- **Windows**: la pagina non è un contesto sicuro, serve
  `--unsafely-treat-insecure-origin-as-secure`; gli argomenti passati *sostituiscono* quelli di
  wry, da ripetere. WebView2 ferma `setTimeout` a finestra nascosta: usare timer nativi.
  Build da Linux: `scripts/mingw-linker.sh`.
- **Android**: ogni client reqwest deve passare da `api::http_client()` (CA lette dai file, il
  verificatore di piattaforma va in panic). Permessi in `Dioxus.toml`, altrimenti negati senza
  dialogo. Dati in `/data/data/<pkg>/files`; URL aperti via Intent. Solo 64 bit. dx non ripulisce
  il progetto Gradle: le icone le gestisce `build.sh`.
- **webrtc-sys** richiede clang ≥ 21 (in CI da apt.llvm.org). `webkit2gtk` e `webview2-com` devono
  coincidere con le versioni usate da wry.
- **Un solo `tokio`** nel crate app: una seconda dipendenza rinominata rompe il desktop.

### Infrastruttura e ambiente locale
- **Docker scavalca UFW**: ogni porta in `ports:` è pubblica; i ban di fail2ban con `ufw` non valgono
  per i container (serve `DOCKER-USER`).
- RustFS gira come utente 10001 (`chown` di `data/s3`) e non ha CORS di default: lo imposta il backend.
- RustFS ≥ 1.1 risponde 400 se `response-content-disposition` non è ASCII: nomi in `filename*`.
  Nelle policy l'azione è `s3:PutBucketCors` (non `CORS`).
- LiveKit locale: avviarlo con `LIVEKIT_NODE_IP=<IP LAN>` e ricrearlo se l'IP cambia (Chrome scarta
  `127.0.0.1`); `use_external_ip: true` ne blocca l'avvio.
- Porta 8080 occupata: backend su 8090, web su 8070.
- Più sessioni sullo stesso albero: modifiche mirate, `rustfmt` solo sui propri file, istanze su
  altre porte. ICE di rustc sulla cache incrementale: `CARGO_INCREMENTAL=0`.
- `/tmp` è un tmpfs piccolo: per build grandi `CARGO_TARGET_DIR` su disco.
- `pkill -f` uccide anche la propria shell: `kill $(pgrep -x fax-server)`.

### Prove E2E
- `puppeteer-core` + Chrome headless con `--use-fake-device-for-media-stream
  --use-fake-ui-for-media-stream` e `userDataDir` persistente. Utenti locali `admin` e `admtest`,
  stanza «E2E nuove funzioni».
- ESM di Node ignora `NODE_PATH`: symlink in `node_modules/` accanto allo script. `setViewport` con
  `isMobile` ricarica la pagina. Upload: creare il `File` nella pagina con `DataTransfer`.
- «Esci» nella barra laterale è il logout. Un client chiuso senza uscire dalla chiamata lascia un
  partecipante fantasma per un po'.
- `cargo test` non ricompila `fax-server`: prima `cargo build -p server`.
- Il wasm di debug è enorme: per provare la UI meglio una build release servita a parte.
- Rete lenta o assente: copia di `index.html` con uno script che ritarda o fa fallire `fetch`.
- Desktop su Wayland: `GDK_BACKEND=x11` + `import -window <id>` per gli screenshot;
  `FAX_DEV_SCRIPT=<file.js>` (solo debug) per pilotare la webview.

## Da fare

- [ ] Backend: lavori di manutenzione del 2026-12-22 (note locali, fuori da git).
- [ ] Prima release con l'updater firmato: firmarla con `scripts/sign-release.sh`, altrimenti le app
      che hanno già il controllo la rifiutano.
- [ ] Condivisione schermo scattosa sul desktop Linux nativo (segnalata 2026-12-18): misurare fps
      e CPU della catena libwebrtc → JPEG → MJPEG.
- [ ] Cancellare release e tag v0.1.1 su GitHub (pubblicati per errore).
- [ ] Secret `ANDROID_DEBUG_KEYSTORE` (`base64 -w0 ~/.android/debug.keystore`), se non già impostato,
      meglio dentro l'environment `release` di GitHub (con approvazione, solo da `main`).
- [ ] Chiave KLIPY in `prod.env` (senza, il pulsante GIF non compare) e prova di una GIF vera.
- [ ] `PUTER_AUTH_TOKEN` in `prod.env` e prova di `/ai-generate-image`, `/ask` e `/say` con Puter vero
      (provati solo con un Puter finto; `/say` mai in una chiamata vera).
- [ ] `/say`: gli MP3 in `__chat/.say/` non si cancellano da soli.
- [ ] Produzione: verificare 7881/tcp e la configurazione LiveKit con una chiamata vera.
- [ ] Stanze cifrate: la cronologia filtra per tipo e probabilmente resta vuota
      (`m.room.encrypted`). Da verificare.
- [ ] Bacheca: invio via coda, ricerca lato server, reazioni, anteprime dei link, risposte.
- [ ] Risposte anche a file e GIF; citazione di messaggi non ancora caricati.
- [ ] Rimozione del rumore sul desktop Linux nativo.
- [ ] Foto delle stanze.
- [ ] `/ai-generate-image` dà errore in produzione (segnalato 2026-12-26), causa non trovata: il
      modello predefinito esiste ancora. Riprovare dopo il deploy e leggere «errore di Puter» nei log.
- [ ] `read_bytes` di Dioxus non ritorna se la lettura del file fallisce: serve un timeout.
- [ ] Notifiche push: backend come push gateway → Web Push (VAPID); FCM/APNs su mobile.
- [ ] E2EE: verifica di altri utenti, backup e ripristino delle chiavi.
- [ ] Media nativi (`livekit`) su Android e iOS; icone iOS (dx non le applica).
- [ ] MatrixRTC per Element Call: la stanza LiveKit è
      `base64_nopad(sha256(json!["<room_id>","m.call#room"]))` e l'identità è un hash, quindi serve un
      endpoint compatibile con lk-jwt-service e power level per gli eventi di stato.

### Da provare
- **Desktop Linux**: chiamata vera (CPU di WebKit, nitidezza, chi parla), effetti webcam e HD con
  camera vera, soundboard, silenzia, audio della chiamata spento, notifiche di sistema, incolla e copia immagini,
  ridimensionamento della finestra, aspetto del redesign.
- **Windows**: microfono e camera, updater, installer su macchina pulita, copia/incolla immagini,
  aspetto del redesign.
- **Android** (telefono vero): APK di release (senza R8) sopra la versione installata, microfono e camera, camera verticale, schermo intero, copia/incolla
  immagini, layout.
- **macOS**: tutto. **Updater**: due release consecutive su ogni piattaforma.
- **Audio e video reali**: rimozione del rumore con una voce (e CPU di GTCRN), volume oltre il 100%,
  canale vocale in due, HD, più schermi condivisi.
- **UI (2026-12-21)**: menu delle immagini, conferma dei canali vocali, legenda sotto il composer.
- **CI nuova** (2026-12-22): prima release in bozza, anche senza macOS.
- **PDF** nell'anteprima con l'host dei file separato; console del browser con la CSP «Report-Only».
- **Altro**: «Elimina canale», ingresso in una stanza che ha già canali, tasti di chiamata nei DM,
  tavolozze oltre a Latte, riavvio vero della VPS, `deploy.sh --rollback`.
