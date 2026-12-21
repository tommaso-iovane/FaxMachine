# Memoria del progetto Fax Machine

Diario delle decisioni, dello stato e delle lezioni apprese. Va **aggiornato a fine di ogni
sessione di lavoro** (vedi `AGENTS.md`). Le voci più recenti vanno in cima a ogni sezione;
le date sono assolute (AAAA-MM-GG).

## Stato attuale (aggiornato 2026-12-21)

- **2026-12-21: menu immagini, legenda della chat, conferma canali vocali**. (1) Clic destro
  su immagini allegate, immagini da link, anteprime dei link e immagine nel visualizzatore →
  menu globale `ImageContextMenu` (`Store::image_menu`, montato nella shell, z-index sopra
  il lightbox): «Copia immagine» (originale, non l'anteprima; su nativo l'app scarica i byte
  con reqwest, su Linux li mette negli appunti GTK con `webview::set_clipboard_image`, se
  gdk-pixbuf non legge il formato o altrove la pagina scrive un PNG con
  `navigator.clipboard.write`; sul web `fetch` dalla pagina, quindi le immagini esterne senza
  CORS non si copiano), «Scarica immagine» (come «Scarica» nei file), «Copia indirizzo»
  solo per le immagini esterne. (2) Legenda sotto il composer nascosta con una container
  query se `.chat` è larga meno di 600 px; l'avviso di caricamento (`.composer-upload`)
  resta. (3) Clic su un canale vocale: si apre l'anteprima e un dialogo «Entrare in 🔊 …?»
  (`Store::voice_join`, `JoinVoiceDialog` nella shell), che avvisa se si lascia un'altra
  chiamata; i tasti di chiamata nei DM restano senza conferma. Clippy 0 warning su nativo,
  desktop e wasm; test app 37. **Non provato** nell'app vera (backend e web locali spenti):
  nessuno dei tre punti, in particolare la copia su WebKitGTK/WebView2 e Android.

- **2026-12-19: redesign completo dell'interfaccia** (richiesta: «aspetto moderno e UX
  comoda», tono caldo e giocoso; restano brand viola e tavolozze). Nuovo sistema in
  `main.css`/`call.css`: barra laterale e login su una lastra viola del brand, pannello di
  lavoro bianco caldo con raggio 24 px, titoli Gabarito 800, testo Manrope (font incorporati
  in fondo a `main.css` come data URI), pesca solo per i contatori dei non letti, schede della
  stanza a pillola, bolle più morbide; chiamata con barra dei controlli galleggiante
  («dock»), controlli squadrati, anello pieno per chi parla, pannello laterale incassato,
  lobby con due tessere grandi per microfono e camera. Etichette in maiuscolo spaziato tolte
  ovunque. Markup toccato solo in 3 punti: tolti `login-glow` (login.rs) e `lobby-icon`
  (call.rs); suggerimento sotto il composer in `<span>`/`<kbd>` invece della riga unita da
  «·» (chat.rs). Verificato con Chrome headless (`admin`, build web di sviluppo): login,
  chat, bacheca, file, lobby, chiamata con pannello Persone, tema scuro, impostazioni,
  telefono 390 px e tavolozza Latte (la barra laterale torna ai colori della tavolozza).
  Clippy 0 warning su nativo, desktop e wasm; test app 37. Confronto prima/dopo in
  `.hallmark/compare.html` (immagini non versionate). **Non provati**: desktop Linux/Windows
  nativi (barra del titolo sulla lastra viola, font data URI in WebKitGTK/WebView2), Android,
  le altre tavolozze oltre a Latte, la tavolozza personalizzata.

- **2026-12-19: tasti di chiamata nei messaggi diretti in stile Discord**. Il tasto
  «Chiama» dentro il gruppo di schede (`.seg.call`) è sostituito da due tasti icona
  (`.dm-call-btn`: telefono = chiamata vocale senza camera, videocamera = videochiamata),
  prima della ricerca e fuori dal gruppo di schede. Il microfono segue le preferenze
  (`call::join_with_camera`). Durante l'avvio il tasto premuto mostra lo spinner; in chiamata i
  tasti spariscono e torna la scheda «Chiamata». Clippy 0 warning su nativo e wasm.
  **Non provato** nell'app vera (ambiente locale spento).

- **2026-12-18: aggiornamento su Windows non proposto + versione nelle impostazioni**.
  Causa non confermata (manca un log su Windows: niente console). Sospetti principali:
  l'attesa dell'updater era un `setTimeout` nella WebView (WebView2 rallenta/ferma i timer
  con la finestra ridotta a icona o coperta) e gli errori del controllo finivano solo in
  `tracing`, invisibili. Ora timer nativo (`matrix_sdk::sleep`), esito dell'ultimo
  controllo in `update::CHECK` e sezione «Versione» in fondo alle impostazioni con versione
  in uso, stato/errore e «Controlla aggiornamenti» (rimostra il banner se l'aggiornamento
  era già stato trovato). Clippy 0 warning su nativo, desktop, wasm e Windows; test app 37.
  **Non provati**: su Windows vero e la resa della sezione nell'app.

- **2026-12-18: 3 punti di `TODO.md`**. Nei messaggi diretti la scheda «Chiamata» diventa
  un tasto che chiama subito (dal 2026-12-19 due tasti icona, vedi sopra). Rimozione del
  rumore predefinita «Leggera» (RNNoise): `DEFAULT_PREFS.noiseFilter` in `call.js`, con
  migrazione una tantum (`version` 2) che toglie un `"off"` salvato prima, perché
  `setPrefs` salvava tutte le preferenze e quell'"off" era quasi sempre il vecchio default.
  Tolto il pulsante tema chiaro/scuro dalla barra laterale (resta in Impostazioni → Aspetto).
  Clippy 0 warning su nativo, desktop e wasm; test app 37. **Non provati** nell'app vera:
  il tasto «Chiama», la migrazione su un localStorage esistente.

- **2026-12-18: pacchetti che installano da soli le dipendenze** (dopo l'AppImage bianco
  su Ubuntu 26.04, v0.2.3; vedi decisioni e insidie). Verificato in container puliti con i
  pacchetti 0.2.3 ripassati da `scripts/build.sh`: `.deb` con le `Depends` di
  `dpkg-shlibdeps` (calcolate in ubuntu:22.04 come in CI) + `Dioxus.toml` → `apt install`
  riuscito su ubuntu:22.04, debian:12 e ubuntu:26.04, `ldd` senza «not found», WebKitGTK e
  plugin GStreamer (anche libav) installati. AppImage leggero (131 → 53 MB, solo
  `libxdo.so.3`) con `AppRun` nuovo: su ubuntu:26.04 pulito chiede, installa con apt e avvia
  il binario (che si ferma solo per la mancanza del display); stesso esito su debian:12, e con
  risposta «n» o senza terminale esce col comando da lanciare. Runtime dell'AppImage
  sostituito con type2-runtime 20251108 statico: su ubuntu:26.04 con `fuse3` e senza
  `libfuse2` il file AppImage vero parte (lo 0.2.3 dava «AppImages require FUSE to run»);
  sul desktop dell'utente parte e **l'utente ha confermato che funziona** (finestra
  normale, video in chat; log: login, sync, messaggio inviato, solo avvisi di WebKit su
  `fakevideosink`/WebVTT perché manca `gstreamer1.0-plugins-bad`, innocui). Sul desktop dell'utente
  l'AppImage leggero parte senza i messaggi dconf/gvfs/ibus. **Non provati**: Windows
  (`+crt-static`, bootstrapper WebView2, controllo di `VCRUNTIME140.dll` in `build.sh`),
  macOS (plist generato), il workflow di release, le finestre zenity/kdialog e pkexec su un
  desktop vero.

- **2026-12-18: canali vocali**. Verificato con Chrome headless (`admin` + `admtest`,
  «Canali E2E …», media finti): dialogo con tipo Testuale/Vocale, `admin` crea «riunioni»
  (si apre la sua anteprima, nessuna chiamata), `admtest` lo vede; clic → si entra subito;
  sotto il canale compaiono `admin` e poi `admin` + `admtest` (l'altro lo vede entro 8 s);
  pannello «Canali E2E · riunioni»; intestazione «🔊 riunioni» nella scheda Chiamata, «#
  General» in chat. Clippy 0 warning nativo/desktop/wasm, test 37 + 31. **Non provati**:
  audio vero tra due persone in un canale vocale, desktop Linux nativo, mobile, eliminazione
  di un canale vocale con gente dentro.

- **2026-12-18: canali, ruoli e badge della bacheca**. Verificato con Chrome headless
  (puppeteer-core, `admin` + `admtest`, stanza nuova «Canali E2E …», build web di sviluppo,
  backend `:8090`): `admtest` promosso Moderatore dal select in Membri, crea «annunci»;
  `admin` ci entra da solo e lo vede nell'elenco; post di `admtest` → badge «1» su
  «annunci» e sulla stanza; tasto destro → «Segna come letto» toglie entrambi e resta letto
  dopo un nuovo login; `admtest` Ospite: niente «Nuovo post» né «Nuovo canale», ma scrive in
  chat. Clippy 0 warning su nativo, desktop e wasm; test server 31, app 37. **Non provati**:
  «Elimina canale» (solo visto nel menu), stanze cifrate con canali, un utente che entra
  nella stanza dopo la creazione del canale (join `restricted` automatico), mobile.

- **2026-12-17: tavolozze di colori** (Impostazioni → Aspetto). Predefinita (Chiaro/Scuro/
  Sistema), Catppuccin Latte/Frappé/Macchiato/Mocha, Dracula, Nord, Gruvbox, Tokyo Night,
  Solarized e «I tuoi colori» (sfondo, testo, primario). Verificato in Chrome headless con
  pagina di prova (main.css + call.css + theme.js, senza l'app): colori applicati, tema
  predefinito invariato, testo scuro sul primario pastello, passaggi tra tavolozze e
  `toggle()`. Clippy senza warning nei file toccati su nativo, wasm e desktop. **Non
  provati**: la scheda Impostazioni dentro l'app vera, `<input type=color>` su WebKitGTK,
  WebView2 e Android.

- **2026-12-17: aggiornamento Android, «App non installata»**. Verificato con `apksigner`
  sugli APK delle release: v0.2.2 e v0.2.3 firmati con certificati diversi (secret
  `ANDROID_DEBUG_KEYSTORE` mai impostato su GitHub) e `versionCode` sempre 1. Workflow ora
  fallisce senza secret; `versionCode` dalla versione (sostituzione provata sul template
  di dx 0.7.11, build Android completa **non** rifatta). **Da fare dall'utente**: impostare
  il secret; chi ha già un APK installato deve disinstallarlo una volta.

- **2026-12-17: 6 richieste** (resize finestra, menu Impostazioni, reazioni sotto il
  messaggio precedente, aggiungi alla chiamata, volume oltre il 100%, camera assente).
  Verificato con Chrome headless (puppeteer-core, `admin` + `admtest` in «Progetto Test»,
  build web di sviluppo, backend `:8090`): barra Rispondi/reazioni sopra la riga precedente
  (`elementFromPoint` su 4 righe; prima le prime 2 erano coperte); menu Impostazioni con
  salto alle sezioni, evidenziazione allo scorrimento e fila di schede su 600 px; volume
  150% → `<audio>` originale muto + elemento `data-boost` in riproduzione, 60% → niente
  boost e `volume` 0,6; «Aggiungi alla chiamata» dal clic destro (squillo ad alice) e invito
  per handle (`admtest` invitato nella stanza, ha accettato ed è entrato); senza webcam
  (enumerateDevices filtrato) niente pulsante camera in lobby, controlli e pannello.
  Clippy 0 warning su nativo, desktop e wasm; test app 37 verdi. **Non provati**: le
  maniglie di ridimensionamento in una finestra vera (Linux/Windows), l'audio amplificato
  ascoltato davvero, il rilevamento camera sul desktop Linux nativo (V4L2 ogni 10 s).
  Nel Continuwuity locale `admtest` ora è membro di «Progetto Test».

- **2026-12-17: incolla immagini sul desktop Linux** (segnalato: funzionava solo sul web).
  Se l'evento `paste` non ha file né testo, la pagina chiede all'app, che legge l'immagine
  dagli appunti GTK (`webview::clipboard_image`, `request_image` → PNG). Clippy 0 warning
  su desktop, nativo e wasm. Lettura GTK provata con una sonda gjs: con `GDK_BACKEND=x11`
  legge il PNG messo con `wl-copy`; su Wayland nativo la sonda (senza finestra a fuoco) non
  riceve nulla, com'è normale. **Non provato** dentro l'app vera.

- **2026-12-17: 3 punti di `TODO.md`** (schermo intero, versione della release,
  aggiornamento automatico). Verificato: compilazione e clippy a 0 warning su nativo,
  desktop Linux, wasm, Windows (`x86_64-pc-windows-gnu`) e Android (`aarch64-linux-android`,
  NDK 29); test app 36 verdi (confronto versioni compreso); guardia della versione nel
  workflow provata in locale coi tag veri (0.1.1 rifiutata, 0.1.10/0.2.1 accettate); stati
  CSS dei pulsanti a schermo intero in Chrome headless. **Non provati**: l'aggiornamento
  vero su nessuna piattaforma (serve una release più nuova di quella installata), il
  pulsante a schermo intero dentro l'app (WebView2/WebKitGTK: in Chrome con `:hover` il
  pulsante c'era già, la causa precisa sulla piattaforma dell'utente non è confermata),
  `open_url` via Intent su un Android vero.

- **2026-12-16: 11 punti di `TODO.md`** (rumore, menu in chiamata, Effetti, avvisi,
  incolla immagini, tema chiaro, «Chiama», trascina e rinomina file, immagini da URL).
  Verificato con Chrome headless (puppeteer-core, `admin` + `admtest` in «E2E nuove
  funzioni», build web di sviluppo, backend `:8090`), 15/15 chat/file e 26/26 chiamata:
  rimozione del rumore scelta in Impostazioni e attiva in chiamata (AudioContext del filtro
  `running`, nessun errore), RNNoise e GTCRN caricati con audio in uscita dal microfono
  finto; clic destro su riquadro e pannello Persone → menu con volume (0,4 sull'`<audio>`),
  silenzia per me, «Silenzia per tutti», profilo, «Già in chiamata con te» al posto di
  «Chiama»; «Effetti» solo a camera accesa; avviso «ha lasciato» fuori dalla vista della
  chiamata, clic che riporta lì; chiamata chiara col tema chiaro (`rgb(238,240,243)`), scura
  col tema scuro; immagine incollata caricata come «Incollata AAAA-MM-GG hh.mm.ss.png»;
  trascina sulla pagina File; rinomina da menu e da matita (nome senza estensione
  selezionato, «/» rifiutato, Esc); link a PNG di Wikimedia mostrato come immagine che si
  apre nel visualizzatore. Clippy 0 warning su server, nativo, desktop e wasm; test server
  30 e app 35 verdi. **Non provati**: qualità reale della rimozione del rumore con una voce
  vera e CPU di GTCRN; incolla su WebKitGTK, WebView2 e Android; rinomina di cartelle con
  molti file (solo test unitari dei percorsi); desktop Linux nativo (lì la rimozione del
  rumore non c'è, vedi decisioni).

- **2026-12-16: chiamate sul desktop Windows, errore `getUserMedia`**. Aggiunto
  `--unsafely-treat-insecure-origin-as-secure=http://dioxus.index.html` agli argomenti di
  WebView2 (`desktop_config` in `main.rs`, vedi insidie). Solo compilato (clippy 0 warning
  su `x86_64-pc-windows-gnu` e Linux desktop); **non provato** su Windows. Il permesso di
  microfono/camera è concesso in automatico (`webview_windows.rs`, gestore di
  `PermissionRequested` con `webview2-com` =0.38.2, la versione di wry): microfono, camera,
  notifiche, autoplay.

- **2026-12-16: Android non chiedeva microfono/camera**. Il manifest generato da dx aveva
  solo `INTERNET`. Aggiunti in `Dioxus.toml` `[permissions]` camera/microphone e
  `[android.permissions]` `MODIFY_AUDIO_SETTINGS` (vedi insidie). Verificato che il manifest della
  build di debug (`dx build --platform android`) contiene CAMERA, RECORD_AUDIO e
  MODIFY_AUDIO_SETTINGS; **non provato** su un telefono.

- **2026-12-14: backend che riparte da solo dopo il riavvio della VPS**. All'avvio
  `fax-server` riprova login del bot e bucket S3 (attesa 1→30 s, `retry` in `main.rs`)
  invece di uscire. Deployato (`scripts/deploy.sh server`, ok). Provato in locale con
  homeserver irraggiungibile (riprova senza uscire); **non provato** un vero riavvio della
  VPS. Chat: riga `.msg-line` a tutta larghezza con sfondo in hover; la barra
  Rispondi/reazioni si ancora al bordo destro della riga e non esce più dalla pagina
  (verificato con Chrome headless a 1280 px; web **non** ancora deployato).

- **2026-12-11: 7 punti di `TODO.md`** (ricerca, menu su mobile, camera verticale, login
  Android, schermo intero, soundboard, workflow di release). Verificato con Chrome headless
  (puppeteer-core, `admin` + `admtest` in «E2E nuove funzioni», build web di sviluppo,
  camera finta verticale 360×640 da un `.y4m`), 16/16: riquadro verticale per la camera
  verticale e 16:9 per l'altra; schermo intero che resta dopo 20 ridisegni; ripiego a tutta
  finestra se la Fullscreen API rifiuta, Esc per uscire; soundboard evidenziata sul proprio
  riquadro e su quello visto dall'altro (badge col nome), secondo clic che la ferma per
  entrambi; a 390 px soundboard/Effetti/HD e menu utente dentro lo schermo; ricerca a 38 px
  con `.app-root.framed`. Clippy 0 warning su nativo, wasm, desktop e
  `aarch64-linux-android` (mobile). **Non provati**: login sull'APK vero (fix TLS solo
  compilato), schermo intero in WebKitGTK e nella WebView di Android, il workflow di
  release su GitHub (YAML valido, passo delle note provato in locale).

- **2026-12-11: qualità HD in chiamata (opt-in per chiamata)**. Pulsante «Qualità HD»
  nei controlli → pannello con due interruttori: «Webcam HD» (1080p30, 5 Mbps, strati
  360p/720p) e «Condivisione schermo HD» (60 fps / 8 Mbps in «Fluida», 30 fps / 6 Mbps in
  «Testo nitido», strati 360p15 + 720p). Spenti a ogni ingresso; badge «HD» sui riquadri
  (attributo `hd` del partecipante). Web: `faxCall.setQuality`; nativo:
  `rtc::set_quality` (camera riaperta a 1080p se offerta in MJPEG, schermo ripubblicato
  dalla stessa cattura). Lo schermo nativo ora è sempre ridotto a stare in 1920×1080
  (`screen::fit`). Clippy 0 warning su nativo, desktop e wasm. Verificato con Chrome
  headless (puppeteer-core, camera/schermo finti, `admin` + `admtest` in «E2E nuove
  funzioni», build web di sviluppo): con HD attivo e il riquadro fissato a HiDPI l'altro
  riceve camera e schermo a 1920×1080 (strati q/h/f pubblicati, `getSettings` dello schermo
  60 fps); senza HD la camera torna a 720p; badge «HD» sui riquadri visto dall'altro;
  uscita e rientro → HD spento. **Non provati**: desktop Linux nativo (solo compilato),
  Android, qualità e CPU reali (headless si ferma a ~20 fps).

- **2026-12-11: effetti della webcam cambiabili durante la chiamata**. Pulsante «Effetti»
  nella barra dei controlli (`CallEffects` in `ui/call.rs`, popover con lo stile della
  soundboard): Nessuno / Sfocato / Immagine, con caricamento dell'immagine
  (`settings::background_image`, condivisa con le Impostazioni). Salva in `bgEffect`/`bgImage`
  con `setPrefs`, che lo applica subito (web: `applyEffect`; desktop Linux: `rtc::effects::set`).
  `setPrefs` ora **lancia un errore** se l'effetto non parte (prima solo `console.warn`: la UI
  mostrava l'opzione scelta senza effetto). Verificato con Chrome headless (build web di
  sviluppo, `admin` nella stanza «E2E nuove funzioni», camera finta): pannello, scelta salvata,
  toast d'errore quando MediaPipe non ha WebGL, ritorno a «Nessuno», chiusura. **Non visto**
  l'effetto applicato davvero: in headless non c'è WebGL, e con `--enable-unsafe-swiftshader`
  la pagina non si carica. Nemmeno provato sul desktop Linux nativo. Clippy 0 warning su
  nativo, desktop e wasm.

- **2026-12-11: 14 punti di `TODO.md`**. Verificato con Chrome headless (puppeteer-core,
  `admin` + `admtest` nella stanza «E2E nuove funzioni», build web di sviluppo, backend
  `:8090`): presenza (pallini online/inattivo, «N online» in Membri), digitazione veloce
  intatta, invio senza ricreare le righe (18 righe tenute + 1 nuova), menu contestuale
  sugli utenti e scheda profilo con bio markdown, orari in ora locale, ricerca (risultati
  evidenziati, salto al messaggio), link d'invito (24 h, dialogo all'apertura, URL ripulito),
  soundboard (suono ricevuto dall'altro, «Silenzia» rispettato, MP3 da 12 s rifiutato, MP3
  da 3 s caricato e suonato), silenzia per me (volume 0 sull'elemento audio), «Silenzia per
  tutti» (microfono dell'altro spento via LiveKit). Clippy 0 warning su nativo, desktop e
  wasm; test server 27 e app 33 verdi.
  **Non verificati**: Android (cartella dati `/data/data/<pkg>/files` e tema DayNight, vedi
  decisioni), chiamata sul desktop Linux nativo (silenzia per me con
  `set_enabled(false)`, soundboard via messaggi dati del crate `livekit`), percentuale di
  upload con file grandi su rete lenta, bio salvata dalle Impostazioni (il campo esteso è
  stato provato solo con curl), mark-as-read, idle dopo 5 min.

- **2026-12-10: guida di hardening della VPS** preparata. Lo stato di sicurezza del server non
  si scrive qui: il repo è pubblico.

- **2026-12-10: effetti della webcam anche sul desktop Linux nativo** (`rtc/effects.rs`):
  sfondo sfocato e immagine di sfondo, con anteprima in Impostazioni. Verificato: test del
  caricamento del modello, e pipeline completa su una foto (`surfer.jpg` con sfocatura e
  con immagine: ritaglio corretto), ~10 ms a fotogramma 512×512 in release. Clippy pulito
  su desktop, nativo e wasm. **Non provato** dentro l'app con una webcam vera (né
  l'anteprima MJPEG in Impostazioni, né la chiamata): misurare CPU/fps a 720p.

- **2026-12-10: risolto il crash del desktop Linux all'avvio di una chiamata** (vedi
  insidie). Clippy pulito su nativo e desktop, wasm compila.

- **2026-12-09 (sera): 7 punti di `TODO.md`** (qualità webcam, connessione, chi parla, CPU
  della webview, risposte, invito in chiamata, copia ID). Verificato con Chrome headless
  (puppeteer-core, camera/microfono finti, due utenti `admin` e `admtest` nella stanza
  «E2E nuove funzioni», archiviata per admin) sulla build web di sviluppo, backend `:8090`:
  - risposte: «Rispondi» al passaggio del mouse, barra sopra il composer (Esc annulla),
    citazione sopra il messaggio vista anche dall'autore, clic → scorre e lampeggia l'originale;
  - Impostazioni → Profilo: pulsante copia accanto all'ID (letto dagli appunti: giusto);
  - chiamata: tacche verdi «Connessione ottima · ping N ms» nella barra e nel pannello in
    basso a sinistra; pannello Persone → «Invita nella chiamata» → all'altro compare il
    banner «ti invita nella chiamata in «stanza»», risponde ed entra; i riquadri di chi parla
    si illuminano (misura locale del volume).
  - clippy pulito su server, nativo, desktop e wasm; 30 test dell'app passano.
  **Non provati**: tutto il lato desktop Linux nativo (solo compilato): flussi MJPEG alla
  misura del riquadro, pausa dei flussi a vista nascosta, strati simulcast scelti da
  `pump_remote`, misura del volume con `NativeAudioStream`, ping dalle statistiche ICE.
  La qualità della webcam e la CPU di WebKit vanno misurate su una chiamata vera.

- **2026-12-09: APK Android per telefoni ARM e con il logo** (`scripts/build.sh android`).
  Un `dx build --target` per ABI (default `aarch64-linux-android x86_64-linux-android`,
  variabile `ANDROID_TARGETS`), jniLibs riunite nel progetto Gradle di dx
  (`target/dx/fax-machine/<profilo>/android/app`), `llvm-strip` in release, icone da
  `crates/app/icons/android/res` (generate da `icons/generate.sh`: classica + adattiva) e
  `gradlew assembleDebug`. Verificato: build ok, `aapt2 dump badging` dà
  `native-code: 'arm64-v8a' 'x86_64'` e icona `mipmap-anydpi-v26/ic_launcher.xml`; APK
  `dist/android/fax-machine-0.1.4-debug.apk` 74 MB. **Non provato** su un telefono né
  nell'emulatore. APK firmato con la chiave di debug (manca `[bundle.android]`).

- **2026-12-09: punti di `TODO.md`**. Solo compilato (clippy pulito su server, nativo,
  desktop, wasm) e 3 test unitari di `shortcuts.rs`; **niente provato a vista**.
  - «Esci» bloccato su «Connessione alla chiamata…»: `leave_call` azzera subito lo stato e
    chiude il media in un task a parte. Motore nativo: il `Cmd::Leave` restava in coda
    dietro al `Room::connect` appeso; ora `leave()` incrementa `Engine::cancel` (watch,
    fuori dalla coda) che interrompe la connessione. Timeout di connessione 25 s, con
    messaggio sulle porte bloccate, sia nativo (`CONNECT_TIMEOUT`) sia in `call.js`, che
    ora chiude anche la stanza orfana se si è usciti durante il `connect`.
  - Mobile: immagini/GIF/anteprime/codice in chat larghe al massimo `92cqi - 4.5rem`
    (`.messages` è un container `inline-size`): le percentuali non vincolano perché la
    bolla prende la larghezza del contenuto. Vale anche per la chat nel pannello della
    chiamata.
  - Scorciatoie personalizzabili: `src/shortcuts.rs` (`GlobalSignal` `SHORTCUTS`, salvate
    con `persist` in `shortcuts.json`/localStorage, per dispositivo). Il listener JS legge
    `window.__faxKeys`; in Impostazioni «Modifica» registra il tasto (serve Ctrl/⌘ o Alt,
    conflitti rifiutati), si può disattivare e ripristinare.
  - Notifiche di sistema su Linux: la WebKitGTK negava `NotificationPermissionRequest`
    (non gestita in `webview.rs`); ora è concessa. `requestPermission` anche con callback;
    si notifica anche con finestra visibile ma senza focus (`foreground()` in `sounds.js`).
    Da provare: che la notifica compaia davvero (WebKitGTK la manda via D-Bus).
  - Porte UDP di LiveKit ridotte a 50000-50040 (limite del provider: 40 porte) in
    `livekit.yaml` e nei compose; `livekit.local.yaml` resta 50000-50100. Va rifatto il
    deploy della config.

- **2026-12-08: GIF da Giphy a KLIPY**. Backend proxy su `api.klipy.com`
  (`/api/v1/{app_key}/gifs/trending|search`), chiave `KLIPY_API_KEY` (`KLIPY_API_URL` per i
  test), paginazione a pagine (`?page=`, da 1). Verificati solo i test unitari sul JSON di
  esempio della documentazione e clippy (server, nativo, desktop, wasm). **Mai provato contro
  KLIPY vero**: in `prod.env` la chiave non c'è ancora, senza il pulsante GIF non compare.
  Deployato (`scripts/deploy.sh server web config`, ok) e rifatti `.deb`, installer
  Windows e web; AppImage fallito come sempre.

- **Sessione 2026-12-08: 11 funzioni nuove** (versione 0.1.3). Verificato con Chrome headless
  (puppeteer-core) sulla build web release, backend proprio su `:8092`, Continuwuity locale e
  un finto Giphy in Python (`GIPHY_API_URL`):
  - admin: promuovi/revoca admin e reimposta password (con «Genera» e «Disconnetti tutte le
    sessioni») dalla UI e via curl; un admin revocato riceve 403 subito anche col JWT vecchio;
    rifiutati auto-revoca, account di servizio, utenti inesistenti; la password non finisce
    nei log;
  - foto profilo: caricata da Impostazioni (ritaglio 256×256 nel canvas), visibile nella
    barra; foto di un altro utente visibile in chat;
  - trascinamento file nella chat (overlay, caricamento in `__chat`);
  - reazioni: rapide, dal selettore, ritiro con un clic, quelle degli altri;
  - emoji: selettore a categorie/ricerca/recenti, `:codice` con suggerimenti, `:heart:` →
    ❤️ all'invio, messaggi di sole emoji in grande;
  - GIF: tendenze, ricerca, invio, apertura a tutto schermo (contro un finto Giphy, prima del passaggio a KLIPY);
  - anteprime dei link (GitHub, YouTube) e blocco SSRF (localhost, IP privati, 169.254,
    nomi DNS che risolvono a loopback);
  - lightbox per immagini e GIF (Esc, clic fuori, apri originale, scarica);
  - scorciatoie in chiamata Ctrl/⌘+Maiusc+M/E/H, anche col cursore nella chat;
  - fissa in alto / archivia: tag salvati sul server, sezioni «Fissate» e «Archiviate».
  **Non provati**: desktop nativo e mobile (solo compilati, clippy pulito anche con `desktop`), le
  azioni della barra laterale su touch.
  **Deploy 2026-12-08** con `scripts/deploy.sh server web config` (prima esecuzione vera dello
  script: ok): nuove rotte in produzione rispondono 401 senza sessione, backend avviato.
  Pacchetti 0.1.3: `.deb`, web, installer NSIS Windows; AppImage fallito come sempre.
  Nel Continuwuity locale restano l'utente `@admtest`, la stanza
  «E2E nuove funzioni» e una foto profilo su `admin`.

- **Sessione 2026-12-07 (sera): deploy di produzione** sulla VPS, con `docker-compose.prod.yml`,
  `Caddyfile.prod`, `livekit.yaml` e `prod.env` (segreti generati sul server, solo lì).
  Quattro host (app, server_name con le stesse rotte dell'app, homeserver, LiveKit): i nomi
  sono in `prod.env` sul server.
  Certificati Let's Encrypt ottenuti da Caddy. Verificato dall'esterno: SPA (anche le rotte
  profonde), `/_matrix`, `.well-known`, login di `@admin`, `/api/session` (admin), upload
  presigned su S3 path-style, token LiveKit. **Non verificato**: una chiamata vera
  (servono 7881/tcp e le porte UDP di LiveKit aperte nel firewall). Immagini costruite dal
  working tree locale (con le icone non ancora committate).

- **Sessione 2026-12-07 (pomeriggio): reti lente**. Verificato in Chrome headless e con curl
  (backend proprio su `:8092`, RustFS e Continuwuity locali):
  - upload multipart: 20 MiB in 3 parti con avanzamento in %, file identico (MD5); con la
    parte 3 bloccata l'upload si interrompe con un messaggio, e ricaricando lo stesso file
    parte solo la parte 3 (da 80%). Via curl: ripresa con `upload_id` e parti esistenti,
    path traversal e numeri di parte rifiutati;
  - coda di invio (`SendQueue`): con `/send` bloccato il messaggio resta in chat «Non
    inviato… Riprova / Annulla», sopravvive al ricaricamento della pagina e parte da solo
    appena la rete torna (una sola copia sul server);
  - cache della cronologia: ricaricando con l'homeserver irraggiungibile la stanza mostra
    subito gli ultimi 100 messaggi.
  - verifica delle sessioni: due Chrome headless con due sessioni di `admin`; attivazione
    della firma incrociata (password) da Impostazioni → Sessioni, «Verifica» su B, B accetta,
    le 7 emoji coincidono, entrambi confermano → «Sessione verificata» e B «Verificata»
    nell'elenco di A. Nel Continuwuity locale `admin` ha ora la firma incrociata attiva e
    diverse sessioni di prova.
  **Non provati**: verifica tra utenti diversi (non supportata: solo le proprie sessioni),
  «Non corrispondono», la verifica sul desktop nativo; la regola di lifecycle per gli upload abbandonati (RustFS non dà errore,
  ma non ho verificato che la applichi), i pulsanti Riprova/Annulla, la coda e la cache sul
  desktop nativo (sqlite; compilato e clippy puliti).

- **Sessione 2026-12-07: punti del «Da fare»**. Verificato con Chrome headless
  (puppeteer-core, camera/microfono finti) sulla build web release, con backend proprio su
  `:8092` e Continuwuity locale:
  - banner della chiamata in arrivo (avviso `rtc.notification` `ring` inviato da `dmtest`):
    compare, «Partecipa» entra e apre la scheda Chiamata del DM; la suoneria parte e si ferma;
  - chat: evidenziazione del codice, `@room` (suggerimento «Tutta la stanza» e messaggio
    evidenziato), scorrimento infinito (150 messaggi fino a «Inizio della conversazione»);
  - File: miniatura dell'immagine, anteprima di testo evidenziata, immagine, Esc chiude;
  - Impostazioni → Effetti della webcam: anteprima con sfondo sfocato (modello MediaPipe
    caricato dagli asset locali), preferenze salvate;
  - livekit-client caricato dagli asset locali (`window.FAX_LIVEKIT_SRC`);
  - via curl: API admin con il nuovo parser (errori tradotti in 400), anteprime `.thumbs/`
    cancellate col file;
  - clippy pulito su server, app nativa, wasm e desktop; 14 + 20 test passano.
  **Non provati**: sfondo con immagine (solo compilato), griglia di più schermi condivisi,
  la modalità «Testo nitido» dello schermo su desktop nativo, notifiche di sistema, suono
  udibile (headless), `docker build` di `Dockerfile.web` (non eseguito) e la CI su GitHub.

- **Chiamate native sul desktop Linux** (2026-12-04, `crates/app/src/rtc/`, vedi
  «Decisioni»). Provato nell'app desktop (build debug, GNOME Wayland con
  `GDK_BACKEND=x11`) contro LiveKit locale, con un secondo partecipante finto (programma
  Rust con video a barre e tono):
  - ingresso dalla lobby, con camera accesa o spenta;
  - microfono pubblicato e ricevuto dall'altro;
  - video remoto nel riquadro (`<img>` MJPEG) con i colori giusti, bordo di chi parla;
  - camera 1280×720 a 30 fps ricevuta dall'altro, con anteprima locale;
  - silenzia (arriva come `muted`), mano alzata propria e altrui;
  - uscita: tracce tolte e camera rilasciata (`fuser /dev/video*` vuoto);
  - in Impostazioni l'elenco di microfoni, camere e uscite viene dal motore nativo.
  **Non provati**: condivisione schermo (serve un clic nel selettore del portale), audio
  sentito davvero dalle casse, cambio dispositivo durante la chiamata, prova del microfono
  in Impostazioni (parte senza errori, ma il vu-meter non si è mosso: forse stanza
  silenziosa), build release/`.deb`, X11 puro.

- **Connessioni lente e banda** (2026-12-04), vedi «Decisioni». Provato nella web app
  (build `wasm-release`) con un fetch finto che fa fallire `/sync`: compare la pillola
  «Connessione assente, riprovo…», un messaggio inviato intanto da un altro client arriva
  da solo ~8 s dopo il ritorno della rete. Prima, sul web, la sync si fermava per sempre al
  primo errore. Provati via curl: URL inline identico tra due richieste con
  `Cache-Control: private, max-age=3600, immutable` da RustFS, gzip sulle API, Caddyfile
  validi (`caddy validate`). Wasm: 18,1 → 10,3 MB (gzip 5,0 → 3,8 MB, zstd 2,8 MB).
  **Non provati**: anteprime delle immagini (upload reale dalla UI), ripristino della bozza
  dopo un invio fallito, simulcast della condivisione schermo, desktop e mobile.

- **Pagina Impostazioni utente** (2026-12-04, `ui/settings.rs`, `View::Settings`): si apre
  dalla card utente in fondo alla sidebar (nome o rotella). Contiene:
  - profilo: nome visualizzato Matrix (`Store::display_name`, caricato in `start`);
  - aspetto: Chiaro/Scuro/Sistema (`faxTheme.mode()/set()`; `Store::dark` sostituisce il
    signal locale della shell);
  - chiamate: microfono, camera, uscita audio (solo se c'è `setSinkId`), volume, riduzione
    rumore/eco/guadagno, prova microfono con vu-meter, prova audio, mic/camera all'ingresso
    (usati come default dalla lobby);
  - password e sessioni attive (vedi «Decisioni»); logout.
  Compila su nativo, desktop e wasm con clippy pulito (verificato su una copia del
  workspace: in quel momento `store.rs` dell'altra sessione non compilava). Provato via
  curl il flusso UIA di Continuwuity per chiudere una sessione. **Non ancora provato a
  vista nell'app**, né il cambio dispositivo durante una chiamata.

- **Media in chat/bacheca senza salti di layout** (2026-12-04): immagini e video stanno in
  un riquadro `.media-frame` a dimensione fissa, con skeleton finché l'URL non arriva.
  Provato nella web app (build release) su «Progetto Test»: dal primo frame lo skeleton
  ha già la dimensione finale. Non provati: un upload nuovo dalla UI con `w`/`h`
  (coperto solo dal test unitario) e la bacheca con allegati media.

- **Niente flash all'avvio** (2026-12-04): main.css e tema sono nell'`<head>` prima del
  primo frame. Prima, per un istante, si vedeva una pagina nera col logo senza stile.
  Verificato che `dx build --platform web` scrive i tag nell'index.html. Compila su
  nativo, desktop e wasm, clippy pulito. **Non provato a vista** sul desktop.

- **Cambio stanza istantaneo** (2026-12-04): cache e precaricamento delle cronologie
  più skeleton (vedi «Decisioni»). Provato nella web app (build release) in Chrome:
  - con la cache il contenuto compare in 1-2 frame (~15-20 ms), anche alla prima visita;
  - con le richieste `/messages` rallentate ad arte si vedono gli skeleton di stanza
    (prima sync), di chat e di bacheca, e poi il contenuto vero.
  Compila su nativo e wasm, clippy pulito. Non provato su desktop e mobile.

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
  - il `.deb` installato (la build debug con `dx build --platform desktop` parte e funziona, 2026-12-04);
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
  di prova `dmtest`:
  - rubrica dal dialog;
  - creazione del DM: `m.direct` contiene solo l'altra persona, l'invito ha
    `is_direct`, il bot entra;
  - messaggio inviato;
  - token di chiamata e lista file nel DM (via curl).
  Non provati: l'auto-accettazione dal lato di chi riceve (nella UI) e una chiamata vera
  in un DM. Al primo istante il DM appena creato compare come stanza normale («Empty
  Room») finché la sync non porta `m.direct`.

## Decisioni di architettura

- **2026-12-19 — Sistema visivo «Squeeze» sul brand**: i nomi delle variabili restano
  quelli di theme.js (`--shell`, `--surface`, `--text`, …) così le tavolozze funzionano
  ancora. Nuovi token `--side-*` per la barra laterale: `.sidebar` ridefinisce in locale i
  token del pannello con i `--side-*`, e i popup aperti dalla barra (`.modal-backdrop`,
  `.context-menu`, `.menu-backdrop`) li riportano ai `--root-*`, letti su `<html>`. theme.js
  imposta anche i `--side-*` (uguali ai colori della tavolozza) e `data-theme` su `<html>`:
  i blocchi dei token scuri ora sono `html[data-theme="dark"]` (la classe `dark` resta per
  le regole dei componenti). Font incorporati in base64 perché il CSS deve funzionare
  offline sul desktop e non è garantito che dx riscriva gli `url()` dentro i CSS.

- **2026-12-18 — Dipendenze installate dai pacchetti** (richiesta dell'utente: «automatiche
  per i sistemi operativi mantenuti»): `.deb` con `dpkg-shlibdeps` dopo `dx bundle` (dx
  scrive solo la lista di `Dioxus.toml`, che ora ha solo ciò che si apre con dlopen);
  AppImage con `crates/app/linux/AppRun` che installa le librerie mancanti via
  pkexec/sudo con apt, col consenso dell'utente (solo Debian/Ubuntu, le distro supportate: l'utente ha chiesto di togliere dnf/pacman/zypper, 2026-12-18); Windows solo NSIS con
  WebView2 `EmbedBootstrapper` (283 MB → installer piccolo) e CRT statico; `.msi` tolto
  (WiX di dx non installa WebView2, l'updater usa NSIS); macOS con `Info.plist` generato
  (`write_macos_plist`). Scartati: AppImage del tutto autonomo, `.rpm`, macOS Intel.
  Runtime dell'AppImage: type2-runtime statico (`APPIMAGE_RUNTIME_VERSION`/`_SHA256` in
  `build.sh`, firma GPG verificata a mano), scaricato in `target/appimage/`.
- **2026-12-18 — AppImage senza GLib/GTK/WebKitGTK incluse**: dopo `dx bundle` si estrae il
  squashfs (offset = fine della tabella delle sezioni ELF del runtime), si tolgono le
  librerie di `usr/lib` tranne `APPIMAGE_KEEP_LIBS` (`libxdo.so.3`) e si rimette insieme col
  runtime originale (`mksquashfs -comp gzip`), senza appimagetool. Requisito per l'utente:
  `libwebkit2gtk-4.1-0` di sistema, come il `.deb`. Scartato il bundle completo alla Tauri
  (helper WebKit + percorso patchato): WebKit vecchia, pacchetto grande, fragile coi driver.

- **2026-12-18 — Canali = stanze Matrix figlie** (richiesta dell'utente, «come Discord»):
  `m.space.child` nella stanza, `m.space.parent` + join rule `restricted` nel canale;
  «General» è la stanza stessa (nessuna migrazione). Chat e bacheca sono del canale; file,
  chiamata e membri della stanza. Il canale lo crea il **bot** (`POST
  /api/rooms/{id}/channels`, moderatori), così chi lo crea non ne diventa creatore
  intoccabile (v12): ruoli, `events_default` e livello dei post copiati dalla stanza, membri
  invitati; il client poi scrive `m.space.child` (il bot non ha potere nella stanza) ed entra.
  I client entrano da soli nei canali mancanti a ogni `RoomsChanged` (`channels::join_channel`).
  Elimina = `m.space.child` vuoto. Kick/uscita/ruoli dalla scheda Membri valgono anche nei canali.
- **2026-12-18 — Canali vocali** (richiesta dell'utente): canali figli come i testuali, con
  `"it.faxmachine.kind": "voice"` nel contenuto di `m.space.child` (`RoomInfo::voice`); la
  chiamata LiveKit è quella della stanza Matrix del canale, quindi token, mute e partecipanti
  funzionano senza cambi al server. «General» vocale = la chiamata della stanza di sempre.
  `Store::voice` dice quale canale vocale mostra la scheda «Chiamata» (`shell::open_voice`,
  usato anche da `focus_room_call`). Clic sul canale = entra subito (`join_with_prefs`), come
  Discord; entrare in un canale vocale non invia l'avviso di chiamata. Chi è dentro:
  `call-participants` ogni 8 s per i vocali della stanza aperta, dal vivo (microfono, voce)
  per la propria chiamata.
- **2026-12-18 — Ruoli per stanza = power level** (`shared::*_POWER`): Proprietario 100
  (o creatore v12), Moderatore 50, Membro 0, Ospite −10. Al primo cambio di ruolo la stanza
  riceve `events_default: -10` e `it.faxmachine.board.post: 0`: gli ospiti scrivono, reagiscono
  e commentano ma non pubblicano post, non invitano, non creano canali. Solo i proprietari
  cambiano ruoli (`m.room.power_levels` richiede 100).
- **2026-12-18 — Post non letti** = post di altri con `ts` > account data di stanza
  `it.faxmachine.board_read` `{ts}` (vale su tutti i dispositivi), calcolati dalle bacheche
  già precaricate. Assente: stanza = «letta fino ad ora» (scritto subito, niente badge per i
  post vecchi), canale = 0. Aprire la bacheca o «Segna come letto» (tasto destro su stanza o
  canale; sulla stanza vale per tutti i canali) aggiorna il valore; il badge somma anche
  menzioni/DM di `Store::unread`.

- **2026-12-17 — Tavolozze in `theme.js`**: ogni tavolozza ha ~12 colori base; `vars()` ne
  ricava tutte le variabili CSS (anche `--call-*`) e le scrive come stile inline su `<html>`,
  che vince su `:root`/`html.dark` senza toccare i fogli di stile. La tavolozza decide anche
  la classe `dark`. Chiavi localStorage: `fax-palette` (id; assente = predefinita, che usa
  ancora `fax-theme`) e `fax-palette-custom` (JSON `{bg,text,primary}`, il resto derivato).
  `--on-primary` (bianco o scuro, il più contrastato) sostituisce `#fff` sopra il primario;
  con testo scuro si aggiunge la classe `primary-light` (colori della sintassi nelle bolle
  proprie). `toggle()` della barra laterale torna alla tavolozza predefinita. Per aggiungere
  una tavolozza basta una voce in `PRESETS`: la UI la legge da `faxTheme.palettes()`.

- **2026-12-17 — Volume per persona fino al 200%**: oltre 1 `<audio>.volume` non basta.
  `call.js` (`setElementGain`) fa passare l'audio da `MediaStreamSource → GainNode →
  MediaStreamDestination` e da un secondo `<audio data-boost>` (che segue `setSinkId`);
  l'elemento di LiveKit resta in riproduzione ma muto (Chrome dà a Web Audio i flussi WebRTC
  remoti solo se un elemento li riproduce). Fino al 100% niente Web Audio.
- **2026-12-17 — Webcam assente**: `Store::has_camera` (vero finché non si sa), aggiornato
  da `ui::call::watch_camera` (evento `devicechange` o 10 s; sul desktop Linux solo
  `camera::list` di V4L2, non `rtc::devices` che aprirebbe ogni volta un modulo audio).
  Si conta `videoinput` prima di filtrare gli id vuoti: senza permesso le voci ci sono ma
  senza id. Il pulsante resta se la camera è accesa; `join_call` ignora `joinCam` senza camera.
- **2026-12-17 — Aggiungi alla chiamata** (`ui::call::add_to_call`): squillo
  (`send_call_invite`); chi non è membro prima riceve l'invito Matrix alla stanza ed entra
  dopo averlo accettato. In chiamata il menu utente mostra «Aggiungi alla chiamata» al posto
  di «Chiama» (che farebbe lasciare la chiamata).
- **2026-12-17 — Ridimensionamento della finestra senza decorazioni**: maniglie HTML fisse
  sui bordi (`titlebar::ResizeHandles`, 7 px, angoli 14 px, in alto 4–6 px) che chiamano
  `drag_resize_window`; tao da solo dà un bordo di 5 px. Nascoste se massimizzata, a schermo
  intero e su macOS.

- **2026-12-18 — Updater: niente timer JS, errori visibili**: le attese dell'updater usano
  `matrix_sdk::sleep` (tokio), non `ui::call::sleep_ms` (`setTimeout` nella WebView, che
  WebView2 può tenere fermo a finestra nascosta). Un errore del controllo o «questa
  installazione non si aggiorna da sola» va in `update::CHECK` e si legge in Impostazioni →
  Versione; anche «nessun pacchetto per la piattaforma» ora è un errore (prima era muto).
- **2026-12-17 — Aggiornamento automatico (`crates/app/src/update.rs`)**: dalle release
  GitHub del repo pubblico (API senza token, 60 richieste/ora per IP: controllo 20 s dopo
  l'avvio e poi ogni 6 ore). Si prende la versione **più alta**, non la «latest» di GitHub
  (una release sbagliata come v0.1.1 diventa «latest» perché è la più recente). Allegato
  controllato con dimensione e `digest` SHA-256 dell'API. Per piattaforma: Windows rinomina
  l'exe in uso in `.exe.old` e lancia `*-setup.exe /S /D=<cartella>` (se la cartella non è
  scrivibile, installer normale al clic); AppImage sostituisce `$APPIMAGE`; `.deb` al clic
  con `pkexec apt-get install`; macOS estrae il `.app` accanto e uno script `sh` in attesa
  del PID scambia i bundle alla chiusura (bundle sostituito a caldo = asset dell'istanza in
  uso persi); Android apre l'APK nel browser (niente installazione silenziosa). Poi banner
  «Riavvia ora». Spento nelle build di debug (`FAX_UPDATE=1` per forzarlo, `=0` per
  spegnerlo); repo cambiabile a compile time con `FAX_UPDATE_REPO`.
- **2026-12-17 — Release: versione mai più bassa dell'ultimo tag** (`release.yml`), e
  formato `X.Y.Z` obbligatorio. APK firmato con la debug.keystore del secret
  `ANDROID_DEBUG_KEYSTORE` (base64), **obbligatorio** dal 2026-12-17: senza il job Android
  fallisce (prima era solo un warning e v0.2.2/v0.2.3 sono uscite con chiavi diverse →
  «App non installata»). `versionCode` = MAGGIORE·10⁶ + MINORE·10³ + PATCH, scritto da
  `scripts/build.sh` nel `build.gradle.kts` di dx (il template lo fissa a 1).
- **2026-12-17 — Pulsanti del riquadro a schermo intero guidati da JS** (classe `full`,
  `idle` dopo 2,5 s senza movimento, anche il puntatore sparisce) invece che da `:hover`;
  il pulsante diventa «Esci dallo schermo intero».

- **2026-12-16 — Rimozione del rumore: RNNoise e GTCRN in AudioWorklet**
  (`assets/noise.js`, `vendor/noise`, npm `@sapphi-red/web-noise-suppressor` 0.4.2, MIT).
  Opzionale (`noiseFilter`: `off`/`rnnoise`/`gtcrn`), separata dalla riduzione WebRTC del
  browser, che resta. Applicata con `LocalAudioTrack.setProcessor` dopo
  `setAudioContext(faxNoise.context())` (AudioContext 48 kHz proprio: senza `webAudioMix`
  LiveKit non ne mette uno e `setProcessor` audio lo pretende). Valutati anche DeepFilterNet3
  (migliore ma modello da CDN e più pesante) e Speex (peggiore). Sul desktop Linux nativo
  il microfono lo cattura l'ADM di libwebrtc, senza un punto dove inserire un filtro: si
  potrebbe con `NativeAudioSource` + cattura propria (cpal) + crate `nnnoiseless`.
- **2026-12-16 — Rinomina file: `POST /rooms/{id}/files/rename` `{from, to}`** (copia +
  cancella in S3, con le anteprime `.thumbs/`; cartelle con tutto il contenuto). Rifiutata
  dentro `__chat/` (i messaggi puntano ai percorsi) e verso nomi che iniziano con `.` o
  già esistenti. Il client manda sempre un nome nella stessa cartella.
- **2026-12-16 — Link a immagini**: l'anteprima dei link (`preview.rs`) riconosce dal
  `Content-Type` PNG/JPEG/GIF/WebP/AVIF/BMP (no SVG) e risponde `is_image: true`; il client
  mostra l'immagine (caricata dal browser con `no-referrer`, come le `og:image`).
- **2026-12-16 — Menu contestuale unico per gli utenti**: in chiamata `UserMenu` aggiunge
  `CallUserControls` (volume, silenzia per me, «Silenzia per tutti»). I riquadri di
  `call.js` lo aprono con `window.__faxTileMenu` (canale `listen_tile_menu`), il pannello
  Persone con `open_menu`.

- **2026-12-11 — Android: CA di sistema dai file, non `rustls-platform-verifier`**.
  reqwest 0.13 (anche quello di matrix-sdk) verifica col verificatore di piattaforma, che su
  Android vuole l'init JNI e le sue classi Kotlin: senza, panic alla prima connessione TLS
  (login bloccato su «Accesso in corso…»). `src/tls.rs` legge le CA da
  `/apex/com.android.conscrypt/cacerts` o `/system/etc/security/cacerts` e le passa con
  `tls_certs_only` (api.rs) e `disable_built_in_root_certificates` +
  `add_root_certificates` (matrix.rs). Ogni nuovo client reqwest deve passare da
  `api::http_client()`. Il login gira anche dentro `catch_unwind`.
- **2026-12-11 — Soundboard: messaggio `{ t: "sb-stop", from, key }`** per fermare un suono
  per tutti; `key` = id del suono incluso o percorso del file della stanza (l'URL presigned
  cambia per utente). Il mittente suona/ferma in locale *prima* di pubblicare
  (`faxCall.localSound`), e i propri suoni si sentono anche con «Silenzia» (che vale solo
  per quelli degli altri). Lo stop non ha la pausa anti-spam.
- **2026-12-11 — Release**: `.github/workflows/release.yml` parte quando cambia
  `Cargo.toml` su main e manca il tag `v<versione>`; build con `scripts/build.sh` su
  Linux (ubuntu-22.04), Windows, macOS (bash da brew), Android (NDK 27.2), web; release solo
  se tutte riescono. Niente iOS (serve la firma). APK firmato con la chiave di debug.

- **2026-12-11 — Alta qualità come scelta per chiamata, non preferenza salvata**
  (richiesta dell'utente: opt-in in ogni chiamata, spenta di default). Il simulcast resta
  anche in HD (chi ha poca banda o un riquadro piccolo riceve uno strato basso; con
  `dynacast` il 1080p si codifica solo se qualcuno lo guarda). Cambiare HD a traccia
  pubblicata = ripubblicarla (la codifica non si cambia al volo): circa un secondo di buco
  per chi guarda. Sul web lo schermo HD resta VP8: con VP9 livekit-client pubblica la
  condivisione in un solo strato SVC (`L1T3`) e chi ha poca banda resterebbe senza.
  Banda: ogni spettatore a tutto schermo costa al server fino a 8 Mbps in uscita.

- **2026-12-10 — Effetti webcam nativi con `tract-tflite`** (pure Rust, niente librerie di
  sistema) sullo stesso `selfie_segmenter.tflite` del web, incluso con `include_bytes!`.
  L'ultimo operatore (`Convolution2DTransposeBias`, custom MediaPipe) `tract` non lo
  conosce: all'avvio si accorcia il vettore degli operatori nel flatbuffer (via la sigmoide
  finale) e si punta l'uscita sul tensore 128×128×16; la convoluzione trasposta 2×2 passo 2
  e la sigmoide si fanno a mano coi pesi float16 letti dal modello. Tutto in I420: maschera
  ingrandita da libyuv (Y e UV in un colpo), sfocatura = riduzione a 1/16 + box 3×3 +
  ingrandimento; maschera mediata 2:1 con la precedente contro lo sfarfallio. Con un
  effetto attivo l'anteprima locale si ricodifica (niente JPEG della camera passato
  così com'è). Effetto in una variabile globale (`effects::set`, da `join`/`set_prefs`),
  letta dal thread della camera. Anteprima delle Impostazioni = `rtc::preview(device)`:
  camera senza sorgente LiveKit, flusso MJPEG in un `<img>`; in chiamata con la camera
  accesa riusa quel flusso; si ferma (aspettando il rilascio del dispositivo) prima di
  `join` o dell'accensione della camera. Profilo dev: `tract-core/linalg/data` a opt 3.

- **2026-12-09 — Qualità webcam**: 720p30 a 2,5 Mbps con strati simulcast 180p/540p (non
  180p/360p) su web e nativo. Web: `adaptiveStream: { pixelDensity: "screen" }`. Nativo:
  `adaptive_stream = false` (l'SDK Rust non conosce i riquadri e il server restava a 180p);
  lo strato lo sceglie `pump_remote` con `set_video_quality` dalla larghezza del riquadro.
- **2026-12-09 — CPU della webview (nativo)**: `call.js` manda a Rust la larghezza dei
  riquadri (`GET /s/<segreto>/<slot>/<px>`, a gradini di 160 px) e i JPEG si codificano a
  quella misura; a griglia parcheggiata le `<img>` perdono `src` (connessione chiusa, niente
  decodifica). Anteprima locale a 15 fps, remoti a 12 fps nei riquadri ≤ 480 px. JPEG a q80.
- **2026-12-09 — Chi parla = misura locale del volume** (soglia RMS 0,02, tenuta 400 ms),
  come Discord: web con Web Audio su ogni microfono (anche il proprio), nativo con
  `NativeAudioStream` sui remoti (il proprio resta quello del server). Senza misuratore si
  usa `ActiveSpeakers` del server.
- **2026-12-09 — Qualità connessione**: `MediaState.quality` (`ConnectionQualityChanged` del
  partecipante locale) e `rtt` (web: ping del canale di segnalazione, interno di
  livekit-client; nativo: nessun ping, `rtt` resta 0 e la UI lo nasconde: vedi insidie 2026-12-10).
- **2026-12-09 — Risposte** solo con `m.relates_to.m.in_reply_to` (niente citazione di
  ripiego, non più richiesta dalla specifica) e l'autore dell'originale in `m.mentions`.
  In lettura si toglie la citazione `> …` dei client vecchi. Solo per i messaggi di testo.
- **2026-12-09 — Invito in chiamata** = `rtc.notification` `ring` con `m.mentions`
  `{ user_ids: [utente], room: false }`; `CallNotify.targets` non vuoto → avvisa solo loro.
- **2026-12-08 — Ruolo admin e password** (richiesta dell'utente): `POST
  /api/admin/users/{id}/admin` (`users make-user-admin`, oppure `force-demote` +
  `force-leave-room` sulla admin room) e `POST /api/admin/users/{id}/password`
  (`users reset-password [--logout]`). `AuthUser::require_admin` ora ricontrolla la admin room
  a ogni richiesta: il flag del JWT da solo lascerebbe poteri a un admin revocato per un'ora.
- **2026-12-08 — Foto profilo**: avatar Matrix standard (`upload_avatar`). I media Matrix
  vogliono l'autenticazione, quindi `Avatar` mostra un `data:` URL scaricato con l'SDK
  (miniatura 96×96, cache dei media); `Store::avatars` per MXID, invalidata dagli eventi
  `m.room.member` (`AppEvent::Profile`). Le stanze restano con le iniziali.
- **2026-12-08 — Reazioni**: `m.reaction`/`m.annotation` in coda di invio; si ritirano con una
  redaction. `m.room.redaction` è ora un `ItemKind` che `push_items` applica togliendo il
  bersaglio. La cronologia della chat chiede anche `m.reaction`.
- **2026-12-08 — Emoji**: crate `emojis` (dati Unicode/gemoji, puro Rust, va su wasm); solo
  emoji fino a Unicode 14. Recenti in `persist` (`recent-emoji`).
- **2026-12-08 — GIF su KLIPY invece di Giphy** (richiesta dell'utente). `customer_id` = hash
  dell'ID Matrix salato con `JWT_SECRET` (KLIPY non vede l'ID vero; cambia se cambia il
  segreto o la versione di Rust, poco male). Si scartano gli elementi `type: "ad"`. Taglia
  `md` (WebP se c'è) per il messaggio, `sm` per la griglia. Il segnaposto della ricerca è
  «Search KLIPY» perché lo esige l'attribuzione KLIPY (eccezione alla regola UI in italiano).
  Gli errori reqwest si riportano `without_url()`: l'URL contiene la chiave.
- **2026-12-08 — GIF**: proxy Giphy nel backend (poi KLIPY, vedi sopra) (`GET /api/gifs`, chiave solo
  sul server; `SessionResponse.gifs` dice al client se mostrare il pulsante). Il messaggio è
  `m.text` con il link nel body (leggibile da altri client) e `it.faxmachine.gif`; l'immagine
  si carica dal CDN del fornitore.
- **2026-12-08 — Anteprime dei link**: `GET /api/link-preview` legge Open Graph lato server
  (cache in memoria 1 h). Anti-SSRF: solo http(s), IP letterali pubblici, risolutore DNS che
  scarta gli indirizzi non pubblici, controllo a ogni redirect; lettura fino a `</head>` o
  2 MiB. L'immagine dell'anteprima la carica il client direttamente (`no-referrer`).
- **2026-12-08 — Fissa/archivia**: tag di stanza dell'utente, `m.favourite` (interoperabile)
  e `it.faxmachine.archived`; sincronizzati tra dispositivi.
- **2026-12-08 — Lightbox globale** (`Store::viewer`, `ImageViewer` nella shell): dentro le
  righe della chat un `position: fixed` resta chiuso nella riga, perché l'animazione
  `msg-in` usa `transform`.
- **2026-12-08 — `scripts/deploy.sh`** per aggiornare la produzione: build locale, `docker
  save | ssh docker load`, sincronizza compose/Caddyfile/livekit.yaml con `cat >` (stesso
  inode per i bind mount) e ricarica Caddy o riavvia LiveKit solo se cambiati; tiene le
  immagini precedenti come `:previous` per `--rollback`. Verifica finale: `/` 200,
  `/_matrix/client/versions` 200, `/api/users` 401 (il `/health` del backend non passa da
  Caddy). Provato solo `config` (nessuna modifica); build/invio, `--pull` e `--rollback`
  non ancora eseguiti con lo script.
- **2026-12-07 — Variante di produzione `docker-compose.prod.yml`**: un solo Caddy pubblico
  con TLS, host presi da `prod.env`, S3 path-style sull'host dell'app (nessun sottodominio
  s3), immagini `fax-server`/`web` costruite in locale e caricate con `docker save | ssh
  docker load` (`pull_policy: never`): il server è troppo piccolo per compilare.
  Il server_name è `matrix.<dominio>` perché il dominio nudo punta altrove.
- **2026-12-07 — Icone dell'app** da `logo.png` (radice), rigenerabili con
  `crates/app/icons/generate.sh` (ImageMagick 7). Il logo sta su una piastrella chiara
  arrotondata (viola su trasparente sparirebbe su barre scure): griglia macOS 824/1024 da
  128 px in su, piastrella quasi a filo per favicon, `.ico` e 32 px.
  - pacchetti desktop: `[bundle] icon` in `Dioxus.toml` (`icons/`); l'.icns lo fa dx dai PNG;
  - finestra desktop: `Config::with_icon` da `icons/window-256.rgba` (RGBA grezzo con
    `include_bytes!`, niente decoder PNG);
  - web: `favicon.ico`, `icon-192.png`, `apple-touch-icon.png` in `assets/`, con
    `document::Link` in `App` (non sul desktop).
  - Android/iOS: dx 0.7.10 ignora `bundle.icon`/`android.icon`/`ios.icon` e usa le sue.
    Android risolto il 2026-12-09 in `scripts/build.sh` (sovrascrive `res/` prima di Gradle).
  Verificato: compila nativo/desktop/wasm, clippy pulito, `dx build --platform web` copia le
  tre icone. **Non provati**: favicon nel browser, icona della finestra, `dx bundle`.
- **2026-12-07 — Verifica delle sessioni con SAS (emoji)**, solo tra le proprie sessioni
  (`verify.rs` + dialogo globale `ui/verify.rs`). Le richieste in arrivo sono eventi
  to-device `m.key.verification.request` (handler in `run_sync`). La firma incrociata si
  crea solo con `bootstrap_cross_signing_if_needed` (mai un reset, che renderebbe non
  verificate tutte le sessioni). Niente QR: si annulla se l'altra parte lo sceglie.
- **2026-12-07 — Upload multipart riprendibili senza stato nel client**: sopra 16 MiB, parti
  da 8 MiB (`api.rs`). `POST /files/multipart` riprende l'upload più recente sullo stesso
  percorso (ListMultipartUploads + ListParts); il client salta le parti il cui ETag è uguale
  all'MD5 locale. URL delle parti chiesti a gruppi di 4 (scadono in 15 min). Sul bucket una
  regola di lifecycle chiude gli upload abbandonati dopo 7 giorni.
- **2026-12-07 — Messaggi di chat dalla `SendQueue` di matrix-sdk** (`enqueue` in
  `matrix.rs`): eco locale subito (`TimelineItem.delivery`), coda salvata nello store,
  ripartenza dopo un errore di rete (5 s) e quando la sync torna online. Eco ed evento vero
  si legano con `unsigned.transaction_id`; la chiave della riga in chat è il txn, così la
  riga non si ricrea alla conferma. Post e commenti della bacheca usano ancora
  `send_raw_retry`.
- **2026-12-07 — Cache della cronologia nello store dell'SDK** (`set_custom_value`, quindi
  sqlite o IndexedDB): l'ultima pagina di chat e bacheca per stanza. Mai per le stanze
  cifrate o di cifratura ancora sconosciuta. Se la pagina nuova non si sovrappone a quella in
  cache, la cache si scarta (c'era un buco).
- **2026-12-07 — Avvisi di chiamata MSC4075**: chi entra in una chiamata vuota invia
  `org.matrix.msc4075.rtc.notification` (`ring` nei DM, `notification` nelle stanze,
  `lifetime` 30 s); si leggono anche i tipi legacy `call.notify`. Il banner globale
  (`IncomingCallBanner`, `notify.rs`) sparisce a scadenza, risposta o quando chi chiama
  esce da LiveKit (controllo ogni 3 s di `call-participants`).
- **2026-12-07 — Suoni sintetizzati con WebAudio** (`assets/sounds.js`): niente file audio
  né licenze. Preferenze per dispositivo in `localStorage` (`fax-sound-prefs`).
- **2026-12-07 — Asset di terze parti inclusi nell'app** (`assets/vendor/`, con hash e
  licenze nel README): livekit-client 2.26.2 e MediaPipe tasks-vision + `selfie_segmenter`
  (~9 MB, caricati solo al primo uso degli effetti). Niente più CDN.
- **2026-12-07 — Effetti webcam = `TrackProcessor` di livekit-client** (`assets/effects.js`):
  segmentazione a 256×144, composizione su canvas, `captureStream`. Nel browser/webview;
  sul desktop Linux nativo vedi la decisione del 2026-12-10 (`rtc/effects.rs`).
- **2026-12-07 — Schermo condiviso**: modalità «Fluida» (30 fps, 4 Mbps, mantiene i fps) e
  «Testo nitido» (15 fps, 2,5 Mbps, mantiene la risoluzione), più un livello simulcast
  720p15. Più schermi insieme: fino a 4 affiancati nello stage; clic per fissarne uno.
- **2026-12-07 — Parser delle risposte `!admin`** in `crates/server/src/admin_reply.rs`,
  con test su risposte reali; la risposta si abbina via `m.in_reply_to`, altrimenti solo
  se arriva da `@conduit:<server>`.
- **2026-12-07 — Client web come immagine docker** (`deploy/Dockerfile.web`: `dx bundle`
  + Caddy); in produzione Caddy fa `reverse_proxy web:80`. CI in `.github/workflows/ci.yml`
  (fmt, clippy/test, wasm, desktop Linux, immagini su ghcr.io dal main).
- **2026-12-07 — Paginazione della chat** con il token `end` di `/messages` (`Store::older`),
  caricando quando lo scroll arriva a 400 px dall'inizio.

- **2026-12-04 — Chiamate native sul desktop Linux** (richiesta dell'utente, invece di
  aprire la chiamata nel browser):
  - Il media passa dal crate `livekit` 0.13 (libwebrtc precompilata da `webrtc-sys`) e non
    da `livekit-client` nella webview. Vale solo con `cfg(all(feature = "desktop",
    target_os = "linux"))`; web, mobile e gli altri desktop non cambiano.
  - Il motore (`rtc/mod.rs`) è un attore in un thread con un suo runtime tokio. Riceve
    comandi da un canale e pubblica `MediaState` su un `watch`, così l'API funziona da
    qualsiasi executor. La UI passa dal modulo `ui::call::backend`, che sceglie tra JS e
    nativo.
  - Audio: `PlatformAudio` (ADM di libwebrtc su PulseAudio/ALSA, con riproduzione
    automatica dei remoti e AEC/NS/AGC). Il volume di uscita non è applicato in nativo.
  - Camera: V4L2 (crate `v4l`), MJPEG 1280×720 decodificato con `zune-jpeg`, altrimenti
    YUYV 640×480. Nell'anteprima locale va il JPEG della camera così com'è.
  - Schermo: `DesktopCapturer` di libwebrtc. Su Wayland usa il portale xdg + PipeWire e la
    traccia si pubblica solo al primo fotogramma, così annullare il selettore non pubblica
    nulla. **Niente** feature `glib-main-loop`: le risposte D-Bus del portale girano già
    nel loop GTK dell'app.
  - Video alla webview: un server HTTP su `127.0.0.1:<porta casuale>` con un segreto
    nell'URL serve un flusso MJPEG (`multipart/x-mixed-replace`) per traccia, mostrato in
    un `<img class="tile-img">`. Si codifica solo se qualcuno guarda, a 20 fps al massimo
    (10 per gli schermi). `call.js` ha la modalità `nativeState(st)`, in cui `people()`
    normalizza i partecipanti dei due motori. Griglia, pin e mani alzate restano in JS.
  - Gli id dei dispositivi audio in nativo sono i **nomi** (gli indici cambiano), le camere
    il percorso `/dev/videoN`. Le preferenze restano in localStorage (`faxCall.prefs`).
  - Solo build debug: `FAX_DEV_SCRIPT=<file.js>` esegue il file nella webview a ogni modifica
    e stampa il risultato su stderr (`main.rs::dev_script`). Su Wayland è l'unico modo per
    pilotare l'app desktop nei test.

- **2026-12-04 — Reti lente e consumo di banda** (richiesta dell'utente):
  - **Sync** (`matrix::run_sync`): loop proprio con `sync_once`, timeout 30 s + 25 s di
    margine, attesa crescente 1→20 s; esce solo con `M_UNKNOWN_TOKEN`. Emette
    `AppEvent::Online(bool)` (pillola in `Shell`) e `AppEvent::Gap(room)` se la timeline è
    `limited`. Filtro caricato una volta (`fax-machine-sync-v1`): niente presenza né
    effimeri (digitazione, ricevute: l'app non li mostra), `limit` 20. Le stanze dello store
    locale si mostrano prima della prima sync.
  - **Cronologie**: `Store::ensure_history` scarica solo se la coppia non è in cache o è in
    `stale` (buco nella sync o errore). Prima Chat e Bacheca riscaricavano 100/500 eventi a
    ogni apertura. Il precaricamento salta con rete lenta/risparmio dati
    (`net::constrained`, solo web) o offline. `load_history` ha un timeout di 45 s.
  - **Invii**: `send_raw_retry` riprova fino a 4 volte con lo stesso transaction id (su
    wasm matrix-sdk non riprova). In chat un invio fallito rimette il testo nel composer.
  - **API backend**: timeout di 30 s, GET e PUT su S3 riprovati sugli errori di rete; sul
    nativo connect 15 s / read 60 s, senza timeout totale per gli upload grandi. Il login
    al backend non blocca più l'avvio (`start` lo fa in sottofondo).
  - **Media**: `ChatFile.thumb` = anteprima WebP/JPEG con lato massimo 1024 px, creata con il
    canvas della webview (`thumb.rs`) per le immagini >200 KB o >1024 px. Sta in
    `<cartella>/.thumbs/` (le voci che iniziano con `.` sono nascoste nella scheda File). Il
    clic apre l'originale. Gli URL inline sono firmati dall'inizio dell'ora corrente
    (validi 1-2 h) con `response-cache-control` fisso, quindi lo stesso file ha lo stesso
    URL e il browser lo prende dalla cache. Il client li tiene in `Store::media_urls` fino
    alla scadenza.
  - **Compressione**: `encode zstd gzip` in entrambi i Caddyfile (sync, API, wasm) e
    `CompressionLayer` gzip in axum. Gli asset `-dxh<hash>` hanno cache `immutable` per un
    anno, index.html `no-cache`.
  - **Wasm**: profilo `wasm-release` (`opt-level="z"`, LTO fat, 1 codegen unit, niente
    debuginfo) e `--debug-symbols false`, usati da `scripts/build.sh web`.
  - **Chiamate**: aggiunto il simulcast della condivisione schermo (strato 720p5). Erano già
    attivi `adaptiveStream` e `dynacast`.

- **2026-12-04 — Impostazioni utente** (richiesta dell'utente):
  - password e chiusura sessioni usano la UIA Matrix (`matrix::change_password`,
    `delete_device`): prima richiesta senza `auth` per la `session`, poi
    `m.login.password`. Una seconda risposta UIA vuol dire password errata.
    Continuwuity risponde `"params": null`, che ruma accetta.
  - Cambiando password il server chiude le altre sessioni (`logout_devices` di default).
  - Le preferenze delle chiamate sono per dispositivo, in localStorage
    `fax-call-prefs`, gestite da `call.js` (`faxCall.prefs/setPrefs/devices/
    startMicTest/stopMicTest/testSpeaker`). `join` le passa a `LK.Room`
    (`audioCaptureDefaults`, `videoCaptureDefaults`, `audioOutput`); `setPrefs` in chiamata
    usa `switchActiveDevice` e `restartTrack`.
  - Il tema resta per dispositivo (localStorage `fax-theme`); «Sistema» toglie la chiave.

- **2026-12-04 — Dimensioni delle immagini in `ChatFile`** (`w`, `h`, opzionali): lette
  all'upload dall'intestazione con il crate `imagesize` (nessuna decodifica, va anche su
  wasm) in `ChatFile::new`. Il riquadro usa `aspect-ratio: w / h` e una larghezza che non
  ingrandisce l'immagine e non supera l'altezza massima. Senza dimensioni (messaggi vecchi,
  video) il riquadro è 4:3 per le immagini e 16:9 per i video, con `object-fit: contain`.

- **2026-12-04 — Cronologie in cache e precaricate** (richiesta dell'utente: il cambio
  stanza era lento):
  - `Store::load_history(room, History::Chat|Board)` scarica la cronologia e segna la
    coppia in `Store::loaded`;
  - `inflight`, letto solo con `peek`, scarta le richieste doppie;
  - dopo ogni `RoomsChanged` un task `spawn_forever` precarica, una alla volta, chat e
    bacheca (niente bacheca nei DM) di ogni stanza nuova, partendo da quella aperta;
  - `Chat` e `Board` mostrano subito la cache e la riaggiornano in silenzio al montaggio
    (`spawn_forever`, così cambiare stanza a metà non lascia la chiave in `inflight`);
  - finché la coppia non è in `loaded` si vede uno skeleton (`ChatSkeleton`,
    `.board-skeleton`); prima della prima sync `RoomView` mostra `.room-skeleton`;
  - gli skeleton compaiono dopo 120 ms, così un caricamento veloce non lampeggia;
  - un errore di caricamento segna comunque la coppia come caricata, così lo skeleton
    non resta per sempre;
  - la cache è solo in memoria e si svuota al logout.

- **2026-12-04 — Barra del titolo personalizzata nel desktop** (richiesta dell'utente):
  - Linux e Windows: finestra `with_decorations(false)` (`desktop_config` in `main.rs`);
    `ui/titlebar.rs` gestisce trascinamento, doppio clic per massimizzare e i pulsanti
    riduci/massimizza/chiudi. Il ridimensionamento dai bordi lo fa già tao per le finestre
    senza bordi.
  - macOS: barra nativa trasparente + `fullsize_content_view`; restano i semafori e il
    menu globale (senza, Cmd+C/V non funzionano). La barra lascia 78px a sinistra.
  - Con le decorazioni spente dioxus toglie da solo il menu di default.
  - La barra mostra la stanza aperta e la pillola «In chiamata». L'altezza è nella
    variabile CSS `--titlebar-h` su `.app-root.framed`, usata da `.shell` e `.login`.
  Provato su Linux (X11 via `GDK_BACKEND=x11`, screenshot con `import -window`): niente
  barra di sistema, quella nuova si vede bene in tema scuro. Non provati:
  - i clic su pulsanti, trascinamento e ridimensionamento;
  - Wayland nativo, Windows e macOS.

- **2026-12-03 — `scripts/build.sh`** (richiesta dell'utente): build di rilascio per
  `all|linux|windows|mac|android|ios|web`, con un menu se lanciato senza argomenti.
  - Pacchetti in `dist/<piattaforma>/`; il sito web viene copiato anche in `deploy/web/`.
  - Un `dx bundle` per ogni tipo di pacchetto, così un formato rotto non fa perdere gli altri.
  - Controlla i prerequisiti per host e salta le piattaforme impossibili (mac/ios solo da
    macOS; Windows da Linux con mingw + `makensis`, solo NSIS).
  Provato su Linux: web ok (anche la copia in `deploy/web/`), `.deb` ok, AppImage fallito
  (vedi insidie); mac e ios saltati come previsto.
  Non provati: android, ios, mac. Windows: l'installer NSIS cross-compilato da Linux si crea
  (2026-12-08), ma non è stato installato né avviato su Windows.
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
- **2026-12-10 — Tuning Continuwuity** (da continuwuity.org/guides/performance), in tutti i
  compose: presence federata spenta (`ALLOW_INCOMING/OUTGOING_PRESENCE=false`; quella locale
  riattivata il 2026-12-11, vedi sotto); `CACHE_CAPACITY_MODIFIER` via env (default
  1.0; <1.0 con poca RAM rispetto ai core, 2.0+ con RAM abbondante); `443/udp` aperto anche
  in `docker-compose.yml` per HTTP/3 di Caddy. Non verificato su un server in esecuzione che
  i nomi env vengano letti. Compressione RocksDB non toccata: va scelta prima del primo avvio.

- **2026-12-11 — Presenza Matrix locale riattivata** (`ALLOW_LOCAL_PRESENCE=true`, idle
  300 s, offline 120 s in tutti i compose; serve ricreare il container Continuwuity). Il
  client imposta `set_presence` nella sync: `Unavailable` dopo 5 min senza input
  (`matrix::IDLE`, `store::watch_idle`). Filtro di sync rinominato `fax-machine-sync-v2`.
- **2026-12-11 — Profilo**: bio nel campo di profilo esteso `it.faxmachine.bio` (spec
  v1.16, max 1000 caratteri, markdown), fuso orario in `m.tz` (sincronizzato all'avvio da
  `Intl`). Nessun backend coinvolto.
- **2026-12-11 — Link d'invito stateless**: JWT firmato con `JWT_SECRET` (claim
  `inv`/`by`/`exp`, leeway 0), durate in `shared::INVITE_TTLS` (1 h predefinita, 24 h,
  1 settimana, 1 mese). All'accettazione il bot invita l'utente se chi ha creato il link è
  ancora membro. Non revocabili singolarmente (solo cambiando `JWT_SECRET`).
- **2026-12-11 — Ricerca**: messaggi via `/search` del server (Continuwuity non indicizza
  i tipi custom); post e commenti della bacheca filtrati lato client su quanto caricato.
- **2026-12-11 — Soundboard**: suoni predefiniti in `crates/app/assets/soundboard/<id>/`
  (`<id>.mp3` + `info.json` col titolo, elenco in `ui/soundboard.rs`); quelli della stanza
  in `__soundboard/` dello storage (MP3 ≤ 10 s e ≤ 1 MB, controllati nel client). Un suono
  è un messaggio dati LiveKit `topic: "soundboard"` (`{t:"sb", id}` o `{t:"sb", url}`
  presigned): ognuno lo suona da sé, con `soundboardMuted`/`soundboardVolume` nelle prefs;
  stop a 10 s anche per i predefiniti più lunghi; cooldown 1,5 s.
- **2026-12-11 — Audio per persona**: solo per sé, in `localStorage`
  (`fax-call-user-audio`); sul nativo solo silenzia (`RemoteAudioTrack::rtc_track().set_enabled`).
  «Silenzia per tutti»: `POST /api/rooms/{id}/call/mute` → LiveKit `MutePublishedTrack`
  sul microfono; serve power ≥ 50 e strettamente maggiore del bersaglio.
- **2026-12-11 — Android**: dati in `/data/data/<pkg>/files` (pacchetto da
  `/proc/self/cmdline`; la cwd è `/`, sola lettura); `scripts/build.sh` passa il tema a
  `Theme.AppCompat.DayNight.NoActionBar` perché la WebView prende `prefers-color-scheme`
  dal tema dell'Activity.

## Lezioni apprese / insidie

- **2026-12-19 — Hot reload di rsx dopo aver tolto un elemento**: dopo aver rimosso
  `lobby-icon` da call.rs, `dx serve` ha continuato a mostrare l'icona senza classe finché
  non è stato riavviato. Per verificare un cambio di markup riavviare `dx serve`.

- **2026-12-18 — Pacchetti di dx senza dipendenze**: il `.deb` 0.2.3 dichiarava solo
  GStreamer e non partiva senza `libxdo3` (assente su Ubuntu 26.04 di serie); l'exe
  Windows (MSVC) importava `VCRUNTIME140.dll`/`VCRUNTIME140_1.dll` e nessun installer le
  porta; il `.msi` non installa WebView2; `[permissions]` di `Dioxus.toml` non finisce
  nell'`Info.plist` macOS. Per ispezionare: `dpkg-deb -I`, `7z x` sull'msi (7zip da
  `apt download 7zip`) + `objdump -p`. Nei test in container con tty finto (`script`)
  serve `DEBIAN_FRONTEND=noninteractive`, altrimenti apt resta fermo sulla domanda di tzdata.
- **2026-12-18 — Il runtime AppImage di dx/linuxdeploy carica `libfuse.so.2`**, assente di
  serie su Ubuntu 22.04+: fallisce prima di AppRun, quindi AppRun non può rimediare. Per
  provare un AppImage bisogna avviare il file, non `squashfs-root/AppRun` (salta il
  runtime). In docker: `--device /dev/fuse --cap-add SYS_ADMIN --security-opt
  apparmor:unconfined` + `fuse3`.
- **2026-12-18 — Distro supportate per Linux: solo Debian 12+ e Ubuntu 22.04+** (deciso
  dall'utente). Provato e scartato l'aiuto all'installazione per le altre: Fedora 45 e Arch
  sono già su OpenSSL 4 (`libssl.so.3` in pacchetti di compatibilità con nomi diversi),
  openSUSE Tumbleweed minimale non ha `ldd`. Quando Debian/Ubuntu passeranno a OpenSSL 4,
  ricontrollare la dipendenza `libssl3` del .deb e di AppRun.

- **2026-12-18 — AppImage di dx = WebKit mista**: linuxdeploy (senza plugin gtk) include
  libwebkit2gtk/GLib di Ubuntu 22.04 (WebKit 2.50.4, GLib 2.72.4) ma non gli helper;
  libwebkit avvia `/usr/lib/x86_64-linux-gnu/webkit2gtk-4.1/WebKitWebProcess` di sistema
  (2.52.6 su 26.04) → finestra bianca. Visto da `/proc/<pid>/maps` dei processi figli.
  Variabili `WEBKIT_DISABLE_*`, `GDK_BACKEND` e AppArmor non c'entrano. Se mai si torna a
  includere WebKit, vanno inclusi anche gli helper.

- **2026-12-18 — ICE di rustc sulla cache incrementale** con due sessioni che compilano
  insieme nello stesso `target/`: `CARGO_INCREMENTAL=0` per ripartire.

- **2026-12-17 — rsx: niente `if` come valore di una prop di componente**
  (`Icon { name: if x { "a" } else { "b" } }` dà «expected `&str`, found `String`» su tutto
  il blocco `rsx!`). Usare un metodo o una variabile calcolata fuori.

- 2026-12-17: **un'animazione CSS con `fill-mode: both` su transform/opacity crea uno
  stacking context per sempre**. Le righe della chat ne avevano uno a testa e, in
  `column-reverse`, la riga precedente (dopo nel DOM) copriva la barra Rispondi/reazioni che
  le sale sopra. Ora `backwards` + `z-index` sulla riga in hover.
- 2026-12-17: `position: sticky` si ferma al bordo del contenuto del contenitore che scorre,
  cioè dentro il suo padding: per incollarlo al bordo serve un `top` negativo pari al padding.
- 2026-12-17: dopo una modifica Rust `dx serve` (web) può restare su «Your app is being
  rebuilt» per le pagine nuove anche a build finita: riavviarlo.

- 2026-12-17: WebKitGTK non mette le immagini incollate in `clipboardData` (nessun item
  `file`), quindi sul desktop Linux le legge Rust dagli appunti GTK. Su Wayland GTK dà gli
  appunti solo a una finestra a fuoco: va bene durante un incolla, ma non per provarlo da
  uno script.

- **2026-12-17 — v0.1.1 pubblicata dopo la v0.1.9**: il commit `f7b1ea5` aveva
  `version = "0.1.1"` in `Cargo.toml` (al posto di 0.1.10/0.1.11). Il workflow l'ha
  rilasciata perché il tag non esisteva; ora la guardia lo impedisce. La release e il tag
  v0.1.1 su GitHub restano da cancellare a mano.
- **2026-12-17 — `open` su Android non funziona** (cerca xdg-open): `files::open_url` ora
  usa un Intent `ACTION_VIEW` via `jni`/`ndk-context` (stesse versioni di tao).
- **2026-12-16 — Un menu che si chiude smonta i suoi task**: azioni che chiudono il menu e
  poi lavorano in asincrono (es. «Scarica» nel menu dei file) vanno in `spawn_forever`.
- **2026-12-16 — `chrono::Local::now()` non va usato su wasm** (niente orologio senza la
  feature `wasmbind`): l'ora locale dei nomi delle immagini incollate la dà la pagina.
- **2026-12-16 — E2E: i permessi di moderazione arrivano dopo l'apertura del menu**
  (membri caricati in asincrono): aspettare la voce «Silenzia per tutti».
- **2026-12-16 — Windows: la pagina non è un contesto sicuro**. dioxus-desktop 0.7 su
  Windows carica `http://dioxus.index.html/` (non https, non `localhost`): Chromium toglie
  `navigator.mediaDevices` e `getUserMedia` fallisce. Soluzione: flag di Chromium
  `--unsafely-treat-insecure-origin-as-secure` con `Config::with_windows_browser_args`.
  Quegli argomenti **sostituiscono** i predefiniti di wry (`--disable-features=msWebOOUI,…`),
  che vanno quindi ripetuti.
- **2026-12-16 — Android: permessi media nel manifest**. wry (`RustWebChromeClient`)
  chiede già a runtime CAMERA e RECORD_AUDIO+MODIFY_AUDIO_SETTINGS quando la pagina chiama
  `getUserMedia`, ma Android nega senza dialogo i permessi non dichiarati nel manifest, e
  wry rifiuta tutto se anche uno solo è negato. dx 0.7 li scrive nel manifest da
  `[permissions]` e `[android.permissions]` di `Dioxus.toml`.
- **2026-12-11 — Release Linux senza pacchetti**: `webrtc-sys` 0.3.55 (livekit) scarica una
  libwebrtc con libc++ «hermetic» e il suo build.rs va in panic se `clang++` è < 21
  (ubuntu-22.04 ha clang 14, la 24.04 clang 18). Nel workflow si installa clang 21 da
  apt.llvm.org e si esporta `CC=clang-21 CXX=clang++-21` (release.yml job linux e ci.yml
  desktop-linux). Verificato in un container `ubuntu:22.04`: build release ok. dx nasconde
  l'errore del compilatore («cargo build finished with errors»): `scripts/build.sh` passa
  `--verbose` a dx quando `CI` è impostata.
- **2026-12-11 — Aggiornamento dipendenze**: GitHub depreca Node 20 nelle action; tutte
  portate all'ultima major su node24 (checkout@v7, setup-java@v6, upload-artifact@v7,
  download-artifact@v8, setup-android@v4, action-gh-release@v3, docker/*@v4/v7).
  Cargo: `cargo update` + base64 0.23, emojis 0.9, livekit 0.13; `webkit2gtk` resta
  `=2.0.1` (deve coincidere con wry). Nessun `cargo outdated`: le major nuove si vedono
  con `cargo update --verbose` (righe «available»). Build release/Android non ancora
  provata in CI dopo l'aggiornamento.
- **2026-12-11 — Schermo intero che si chiude da solo**: `render()` di call.js rimetteva
  ogni riquadro in coda con `appendChild` a ogni ridisegno (anche «chi parla»), e spostare
  nel DOM l'elemento a schermo intero ne fa uscire. Ora si riordina solo se l'ordine cambia
  e mai l'elemento a schermo intero. Se si esce entro 1,5 s senza averlo chiesto (WebView
  Android senza `onShowCustomView`) si ripiega su `.tile.maximized`.
- **2026-12-11 — `animation: pop` con `fill: both` annulla `transform`**: i pannelli dei
  controlli di chiamata (centrati con `translateX(-50%)`) uscivano a destra; ora `translate`.
- **2026-12-11 — rsx: `if c { "a" } else { "b" }` dà una `String`**, non `&'static str`: per
  props `&'static str` (es. `Icon { name }`) serve una funzione.
- **2026-12-11 — E2E: «fantasmi» in LiveKit**: un browser chiuso senza `faxCall.leave()`
  resta in stanza con la stessa persona; nei test cercare i riquadri per `data-key`.
- **2026-12-11 — puppeteer `setViewport` con `isMobile`/`hasTouch` ricarica la pagina**
  (e fa uscire dalla chiamata): per provare il layout stretto basta la larghezza.
- **2026-12-11 — Stanze v12: i creatori non sono in `m.room.power_levels.users`** (potere
  illimitato, MSC4289). Il server li ricava da `m.room.create?format=event` (mittente +
  `additional_creators`), vedi `homeserver::power_level`; senza, il creatore risultava 0.
- **2026-12-11 — Lista Dioxus senza chiave**: la chiave era sull'elemento dentro un
  `if let`, non sulla radice del `for`, quindi ogni invio ricreava (e animava) tutte le
  righe. Ora `MessageRow` con `key` alla radice; il composer è una textarea non
  controllata (senza `value`) in un componente separato, così la digitazione non
  ri-renderizza la chat.
- **2026-12-11 — CSS multicolonna con altezza fissa scorre in orizzontale**: le GIF stanno
  in `.gif-cols` dentro un contenitore `.gif-grid` con `overflow-y: auto`.
- **2026-12-10 — Android, «Duplicate resources» su `ic_launcher`**: dx 0.7 non ripulisce il
  progetto Gradle in `target/dx/.../android/app`. Le nostre `ic_launcher.png`, rimaste da una
  build precedente, finivano accanto alle `.webp` che dx riscrive, e il `gradle` lanciato da
  `dx build` falliva. Ora `scripts/build.sh` (`drop_icons`) toglie le icone prima di ogni
  `dx build` e le rimette alla fine. Verificato: build riuscita sul progetto con le .png rimaste, APK con arm64-v8a+x86_64
  e icona adattiva.
- **2026-12-10 — Docker scavalca UFW**: le porte in `ports:` dei compose sono aperte da
  regole iptables di Docker valutate prima di UFW. Per non esporre un servizio non
  pubblicarne la porta; un ban di fail2ban con `banaction = ufw` non vale per le porte dei
  container (servirebbe la catena `DOCKER-USER`).

- **2026-12-10 — `tract-tflite` non accetta operatori custom** né permette di registrarne
  (il `Registry` è privato): per i modelli MediaPipe togliere gli operatori finali dal
  flatbuffer e calcolarli a mano (vedi `rtc/effects.rs::load`). `gen` è parola riservata
  in edition 2024.

- **2026-12-10 — Mai chiamare `Room::get_stats()` sul desktop nativo.** L'app Linux si
  chiudeva (SIGABRT) appena entrata in chiamata: `libwebrtc` 0.4.2
  (`native/peer_connection.rs:453`) fa `serde_json::from_str(..).unwrap()` sulle statistiche
  dentro una callback C++; il JSON di libwebrtc non era valido («key must be a string») e il
  panic attraverso `cxx` abortisce il processo, senza modo di intercettarlo. Tolta la misura
  del ping ogni 2 s (`measure_rtt`). Trovato con `gdb` sul `.deb` 0.1.5 contro la produzione.

- **2026-12-09**: la classe `.invite` di `main.css` (schermata d'invito: testo centrato,
  animazione `pop`) colpisce qualsiasi elemento con quella classe: per la lista del pannello
  Persone si usa `.invitable`. Con `dx serve` un cambio di classe in `rsx!` arriva solo ai
  client già aperti (hot reload): una pagina nuova riceve il wasm vecchio finché non si
  ricompila. ESM di Node ignora `NODE_PATH`: per puppeteer-core globale serve un symlink in
  `node_modules/` accanto allo script.

- **2026-12-09 — Android a 32 bit impossibile con dioxus 0.7**: `manganis` ha
  `compile_error!("Only 64-bit Android targets are supported")` su `armv7-linux-androideabi`.
  I telefoni ARM si coprono con `arm64-v8a`. dx compila una sola ABI per volta e rigenera
  `res/` con le sue icone a ogni build: le nostre vanno copiate dopo l'ultimo `dx build`.
- **2026-12-08 — Di nuovo `spawn` cancellato dallo smontaggio**: fissare/archiviare sposta la
  voce in un'altra sezione della barra, il `RoomItem` si smonta e la richiesta non partiva mai
  (nessun errore, solo l'aggiornamento ottimistico). Stesso rischio per l'ultima reazione e
  per il selettore GIF che si chiude: ora `spawn_forever`.
- **2026-12-08 — Un errore di foto profilo va messo in cache** (`None`): altrimenti a ogni
  render si ripete il GET (404 per chi non ha foto).
- **2026-12-08 — YouTube mette i tag Open Graph dopo ~860 KB** di HTML.
- **2026-12-08 — Puppeteer**: `click({clickCount: 3})` non seleziona il testo negli input del
  login; usare Ctrl+A + Backspace. Headless risponde `hover: none` alle media query.

- **2026-12-08 — `dx bundle` per Windows da Linux (mingw)**: dx 0.7 aggiunge sempre i flag
  MSVC `-Clink-arg=/SUBSYSTEM:WINDOWS` e `/ENTRY:mainCRTStartup`, anche col target `-gnu`, e
  il linker mingw fallisce con «cannot find /SUBSYSTEM:WINDOWS» (`cargo build` invece passa).
  Soluzione: `scripts/mingw-linker.sh` come `CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER`
  (toglie i flag e usa `-mwindows`, l'exe risulta «Windows GUI»). Inoltre dx scarica NSIS
  per Windows e cerca un `makensis` nativo in `~/.local/share/.dx/tools/nsis-3.11/`:
  `build.sh` ci mette un link al `makensis` di sistema. Tutte e due le cose sono in `scripts/build.sh`.
- **2026-12-08 — Chiamate desktop Linux in produzione: «motore delle chiamate non
  disponibile»**. Con la feature `desktop` rustls 0.23 ha due provider (`aws-lc-rs` da
  matrix-sdk/reqwest 0.13, `ring` da `livekit-net`/reqwest 0.12): alla prima connessione
  `wss://` LiveKit va in panic («no process-level CryptoProvider»), il thread `fax-call`
  muore e ogni `ask` riceve il canale chiuso. In locale non si vedeva perché LiveKit era su
  `ws://`. Fix: `main` installa `aws_lc_rs::default_provider()` (dipendenza `rustls` diretta
  non-wasm).
- **2026-12-07 — Continuwuity v26.11 risponde 200 `{}` a `GET /profile/<mxid>` anche per
  utenti inesistenti**: il vecchio controllo `user_exists` rifiutava ogni creazione con
  «esiste già». Ora si chiama direttamente `users create` e «Username is not available»
  diventa un 400 (`admin_reply::username_taken`). Verificato in produzione: duplicato
  `admin` → 400, nuovo utente → 201.
- **2026-12-07 — matrix-sdk 0.20 richiede rustc 1.96**: le immagini `rust:1.95` fallivano
  `dx bundle` («no output location»); i Dockerfile ora usano `rust:1.100-bookworm`.
- **2026-12-07 — RustFS gira come utente 10001**: con un bind mount creato da docker (root)
  va in crash loop con «File access denied». Serve `chown 10001:10001 data/s3`.
- **2026-12-07 — Upload dalla UI nei test headless**: Chrome non legge i file della
  scratchpad (`NotReadableError`); si crea il `File` nella pagina (`DataTransfer`) e si
  invia `change`. E se la lettura fallisce, `read_bytes` di Dioxus non ritorna mai: il
  pulsante resta su «Caricamento» (da gestire con un timeout, se capita a utenti veri).
- **2026-12-07 — Un solo `tokio` nel crate app**: una seconda dipendenza rinominata
  (`package = "tokio"`) rompe il build desktop («depends on crate tokio multiple times with
  different names»). Ora `tokio` è sempre presente con solo `sync` e la feature `desktop`
  accende `tokio/rt-multi-thread`, `time`, `macros`.
- **2026-12-07 — Test E2E senza estensione Chrome**: `puppeteer-core` globale +
  `/usr/bin/google-chrome` headless con `--use-fake-device-for-media-stream
  --use-fake-ui-for-media-stream` e profilo persistente (`userDataDir`) per restare loggati.
  Attenzione: il pulsante «Esci» della barra laterale è il logout, non l'uscita dalla chiamata.
- **2026-12-07 — `cargo test` non ricompila il binario `fax-server`**: prima dei test E2E con
  curl serve `cargo build -p server`, altrimenti gira un binario vecchio.
- **2026-12-07 — Dopo `join_call` `Store::call` non è ancora impostato** (la connessione è in
  un task): per aprire la vista usare `focus_room_call(store, rid)`, non `focus_call`.
- **2026-12-07 — Stile `code` in linea nei messaggi propri** finiva anche dentro i blocchi
  evidenziati (righe a strisce): annullato per `.code-block pre code`.

- **Panic «keyed siblings must each have a unique key» su desktop Linux** (2026-12-04):
  le `<option>` dei dispositivi in Impostazioni hanno `key: d.id`, e `enumerateDevices`
  di WebKitGTK può restituire lo stesso `deviceId` più volte. I doppioni ora si tolgono
  in `call.js` (`devices`) e in `settings.rs` (`load_devices`). In Dioxus le chiavi
  duplicate fanno panico (in debug), non sono un semplice avviso: le liste con chiavi
  che vengono da fuori vanno deduplicate. La causa è dedotta dal codice e dal messaggio
  (6 elementi, 3 chiavi): il panico non è stato riprodotto. Gli avvisi «Copy Value
  created in ScopeId(3, "root")» sullo `Store` sono innocui, perché lo scope `App` vive
  quanto il programma.

- **matrix-sdk su wasm non riprova e non ha timeout** (2026-12-04): `http_client/wasm.rs`
  ignora `RequestConfig`. In più `sync_with_callback` termina al primo `Err`, anche sul
  nativo dopo pochi tentativi. Per le richieste lunghe usare `matrix_sdk::timeout::timeout`
  e `matrix_sdk::sleep::sleep`, che funzionano su entrambi i target.
- **URL presigned e cache del browser** (2026-12-04): ogni parametro firmato fa parte
  dell'URL. Un `response-cache-control` con `max-age` variabile cambiava l'URL a ogni
  secondo: deve essere un valore fisso.
- **Simulare la rete assente nel web**: copiare `index.html` in `flaky.html` con uno script
  in testa che fa fallire `window.fetch` per gli URL `/sync` quando `window.__failSync` è
  vero. La pillola compare dopo la fine della long-poll in corso (fino a ~30 s).

- **Larghezze in % dentro le bolle della chat** (2026-12-04): la bolla si adatta al
  contenuto, quindi `width: min(28rem, 100%)` collassa (~170 px). Usare una larghezza
  fissa con `max-width: 100%`.

- (2026-12-04) `document::Stylesheet`/`Script` nel componente si caricano solo dopo il
  primo render, quindi si vede un frame senza CSS. Rimedio:
  - web: `AssetOptions::css()/js().with_static_head(true)`;
  - desktop: `Config::with_custom_head`, con theme.js inline (`include_str!`).
  `dx` non garantisce l'ordine dei tag statici, quindi call.css (che sovrascrive
  main.css) resta nel componente su web.

- **Web: dopo un ricaricamento a volte la prima sync tarda 10-15 s** (2026-12-04),
  osservato navigando via da una pagina con richieste ancora appese. Probabilmente è il
  lock dello store IndexedDB di matrix-sdk tenuto dalla pagina precedente. Non è
  indagato; non dipende dalla cache delle cronologie, che parte solo dopo la sync.
- **Per vedere gli stati di caricamento in locale** (2026-12-04): copiare `index.html`
  della build in `slow.html`, con uno script in testa che ritarda `window.fetch` per gli
  URL `/messages`. In locale il caricamento è troppo veloce per vederli.

- **Screenshot dell'app desktop su GNOME Wayland** (2026-12-04): il portale nega lo
  screenshot e `import -window root` non funziona. Si avvia l'app con `GDK_BACKEND=x11`,
  si trova l'id con `xwininfo -root -tree | grep '"Fax Machine"'` e si usa
  `import -window <id> shot.png`.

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
  **Correzione 2026-12-04: la diagnosi su `nice` era sbagliata.** Con `gstreamer1.0-nice`,
  `-plugins-bad` (`webrtc`, `dtls`, `srtp`) installati, `RTCPeerConnection` resta
  `undefined` (sonda gjs + WebKit2 4.1 con `enable-webrtc`). La WebKitGTK di Ubuntu 26.04
  (2.52.6, sia 4.1 sia 6.0) è **compilata senza WebRTC**: non linka `libgstwebrtc-1.0` né
  `libgstsdp-1.0` e non contiene `webrtcbin`. Nessun pacchetto lo risolve. Per controllare
  un'altra distro: `ldd $(readlink -f /usr/lib/x86_64-linux-gnu/libwebkit2gtk-4.1.so.0) | grep gstwebrtc`.
  Risolto con le chiamate native (`src/rtc`, vedi «Decisioni»). Tolti `nice` e
  `-plugins-bad` dalle `depends` del `.deb`.

- **`/tmp` è un tmpfs da 16 GB quasi pieno** (2026-12-04): una build Rust con libwebrtc nello
  scratchpad fallisce con «No space left on device». Usare `CARGO_TARGET_DIR` su disco
  (es. `~/.cache/...`).
- **`pkill -f <percorso>` uccide anche la shell che lo lancia** se il percorso compare nella
  riga di comando. Per chiudere l'app usare `kill $(pgrep -x fax-machine)`.
- **Camera in build debug a ~6 fps** (2026-12-04): `zune-jpeg` senza ottimizzazioni ci
  mette ~150 ms per fotogramma 720p. Ora `[profile.dev.package.zune-jpeg]` ecc. hanno
  `opt-level = 3` e si arriva a 30 fps.
- **Un'app chiusa senza «Esci» lascia un partecipante fantasma** in LiveKit finché il server
  non lo scarta (decine di secondi): nella griglia compare un riquadro in più.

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

## Da fare
- [ ] Release 0.4.2 (2026-12-18, prima con i pacchetti del 2026-12-18; la 0.4.1 è uscita prima
      del merge della PR #1): controllare il workflow (squashfs-tools/`unsquashfs -o` e
      `dpkg-shlibdeps` in CI, `+crt-static` e bootstrapper WebView2, plist macOS) e provare
      l'AppImage pubblicato su Ubuntu 26.04.
- [ ] Condivisione schermo scattosa sul desktop Linux nativo (segnalata 2026-12-18, rispetto
      a Windows/WebView2): misurare fps e CPU della catena libwebrtc → JPEG → MJPEG `<img>`.
- [ ] Cancellare release e tag v0.1.1 su GitHub (pubblicati per errore il 2026-12-16).
- [ ] Creare il secret `ANDROID_DEBUG_KEYSTORE` (`base64 -w0 ~/.android/debug.keystore`)
      perché gli APK delle release si installino uno sopra l'altro.
- [ ] Provare l'aggiornamento automatico vero su Windows (NSIS), AppImage, .deb, macOS e
      Android con due release consecutive.
- [ ] Confermare sulla piattaforma dell'utente che il pulsante a schermo intero ora resta.
- [ ] Provare la rimozione del rumore con una voce vera (RNNoise/GTCRN) e misurare la CPU
      di GTCRN; portarla sul desktop Linux nativo (vedi decisioni 2026-12-16).
- [ ] Provare l'incolla di immagini su desktop Linux (lettura dagli appunti GTK, 2026-12-17; X11 e Wayland), Windows e Android.
- [ ] Provare la qualità HD in una chiamata vera (2026-12-11): nitidezza a 1080p, CPU con
      effetti webcam a 1080p, rampa della banda, ripubblicazione dello schermo al volo;
      sul desktop Linux nativo anche camera a 1080p (V4L2) e schermo 4K ridotto.
- [ ] Provare su un telefono Android vero (login e tema scuro ok nell'emulatore il 2026-12-11): camera verticale e schermo intero (ripiego a tutta finestra).
- [ ] Primo giro del workflow di release su GitHub: il 0.1.7 è fallito su Linux (clang < 21,
      sistemato 2026-12-11, da rilanciare con «Run workflow»).
- [ ] Firma dell'APK di release (`[bundle.android]` + segreti nel workflow).
- [ ] Provare sul desktop Linux nativo (2026-12-11): soundboard (invio/ricezione via
      `livekit`), silenzia per me, «Silenzia per tutti».
- [ ] Ricerca nei post della bacheca lato server (ora solo su quanto già caricato).
- [ ] Eliminare/rinominare i suoni della stanza direttamente dalla soundboard (ora da File).
- [ ] Applicare la guida di hardening alla VPS (2026-12-10).
- [ ] Provare sul desktop Linux nativo con una chiamata vera (2026-12-09): CPU di
      WebKitWebProcess con la camera accesa prima/dopo, nitidezza della webcam ricevuta, tacche
      e ping, bordo di chi parla, flussi fermi quando si esce dalla vista della chiamata.
- [ ] Risposte anche a file/GIF dal composer e in bacheca; citazione di un messaggio non
      ancora caricato (ora «messaggio non caricato»).
- [ ] Chiave KLIPY in produzione (`KLIPY_API_KEY` in `prod.env`, da partner.klipy.com; in
  «Testing» max 100 richieste/ora, poi chiedere l'accesso Production) e prova di una GIF vera.
- [ ] Facoltativo: chiamare `POST /api/v1/{key}/gifs/share/{slug}` all'invio (personalizzazione KLIPY).
- [ ] Foto delle stanze; reazioni e anteprime anche in bacheca (incolla immagini nel composer fatto 2026-12-16).
- [ ] La cronologia della chat filtra per tipo (`m.room.message`, `m.reaction`): nelle stanze
      cifrate gli eventi sono `m.room.encrypted` e la cronologia caricata resta vuota (da
      verificare, è precedente a questa sessione).
- [ ] Produzione: UDP 50000-50040 aperte (2026-12-09); verificare
      7881/tcp, rifare il deploy di `livekit.yaml`/compose e provare una chiamata vera.
- [ ] Provare a vista: Esci durante «Connessione…» con porte bloccate (web e desktop Linux),
      chat su telefono, registrazione scorciatoie, notifiche di sistema su Linux.
- [x] Login: homeserver predefinito = origine della pagina sul web, l'host di produzione (`login.rs`)
      altrove (`PROD_HOMESERVER` in `ui/login.rs`, sostituibile con `FAX_DEFAULT_HOMESERVER`
      in compilazione) (2026-12-07/08).
- [ ] Media nativi con il crate `livekit` (Rust) anche per Android e iOS, dove la
      webview non supporta bene WebRTC o `getDisplayMedia` (non verificabile qui).
- [ ] Eventi MatrixRTC (`org.matrix.msc3401.call.member`) per interoperare con Element Call.
      Note raccolte il 2026-12-07: Element Call usa lk-jwt-service; la stanza LiveKit è
      `base64_nopad(sha256(json!["<room_id>","m.call#room"]))` e l'identità è un hash, non
      l'MXID, quindi serve un nostro endpoint compatibile o un cambio del nome stanza. Gli
      utenti normali non possono inviare eventi di stato: servono power level adatti alla
      creazione delle stanze.
- [x] Parsing delle risposte `!admin` più robusto (2026-12-07, `admin_reply.rs`).
- [x] Reti lente: cache delle cronologie (store dell'SDK), coda di invio con eco locale
      (`SendQueue`), upload multipart riprendibili (2026-12-07). Resta: bacheca via coda.
  - [x] livekit-client in locale con versione fissa (2026-12-07, 2.26.2).
  - [x] Cancellare `.thumbs/` insieme al file (2026-12-07).
- [x] Chat: syntax highlighting, `@room`, notifica delle menzioni, anteprime file (2026-12-07).
- [x] `Dockerfile` per il client web e pipeline CI (2026-12-07). Da provare: `docker build -f
      deploy/Dockerfile.web .` e il primo giro della CI su GitHub.
- [x] Ottimizzazione condivisione schermo (2026-12-07): da misurare su una rete vera.
- [x] Effetti webcam: sfocatura e immagine di sfondo (2026-12-07 web/webview; 2026-12-10
  desktop Linux nativo).
- [ ] Provare gli effetti nativi con una webcam vera: anteprima in Impostazioni, chiamata,
  CPU e fps a 720p (se serve, segmentare un fotogramma sì e uno no).
- [x] Più schermi condivisi visibili insieme (2026-12-07): da provare con 2+ persone vere.
- [x] Notifiche di chiamata in app con suoneria e risposta dal banner (2026-12-07).
- [ ] Notifiche push. Idea: il backend fa da push gateway (`/_matrix/push/v1/notify`) e
      inoltra in Web Push (VAPID) a un service worker; per Android/iOS servono FCM/APNs.
- [x] Verifica dei dispositivi E2EE tra le proprie sessioni (2026-12-07). Resta: verifica di
      altri utenti (dal pannello Membri) e ripristino delle chiavi (backup/recovery).
  - [x] Paginazione infinita della chat (2026-12-07).
- [x] Icone dell'app da `logo.png` (2026-12-07). Restano: icone iOS (dx 0.7 non le
      applica; Android fatto 2026-12-09) e la prova di un `dx bundle` desktop vero.
