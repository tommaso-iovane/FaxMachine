# 📠 Fax Machine

App di comunicazione in tempo reale scritta in Rust, basata sul protocollo **Matrix**.
Gira su desktop, mobile e web con un unico codice ([Dioxus](https://dioxuslabs.com)).

| Funzionalità | Come è realizzata |
|---|---|
| Chat di stanza | Eventi `m.room.message` (matrix-rust-sdk) |
| Bacheca di post (con commenti) | Eventi custom `it.faxmachine.board.post` / `.board.comment` nella stanza |
| Cartella file per stanza | Storage S3-compatibile, URL presigned rilasciate dal backend solo ai membri |
| Videochiamate + condivisione schermo | SFU [LiveKit]: ogni partecipante pubblica camera, microfono e schermo, anche in più persone insieme |
| Account creati solo dall'admin | Registrazione disattivata su Continuwuity; pannello admin nell'app |

## Architettura

```
 ┌───────────── app (Dioxus: desktop / mobile / web) ─────────────┐
 │ matrix-sdk ──► Continuwuity (chat, bacheca, stanze, membri)     │
 │ HTTP+JWT  ──► fax-server  (admin utenti, file S3, token call)   │
 │ livekit-client (webview) ──► LiveKit SFU (audio/video/schermo)  │
 │ PUT/GET presigned ──► S3 (RustFS o altro)                        │
 └─────────────────────────────────────────────────────────────────┘
```

```
crates/
  shared/   DTO condivisi client/server
  server/   backend axum "fax-server"
  app/      client Dioxus (UI + integrazione Matrix)
deploy/     docker-compose: continuwuity, livekit, rustfs, fax-server, caddy
```

### Il backend e Continuwuity

Continuwuity non ha un'API HTTP di amministrazione: si amministra con comandi
`!admin …` inviati nella admin room (`#admins:<dominio>`). Per questo
`fax-server` usa un **account di servizio** `@fax-bot:<dominio>`, admin del server, che:

- **identifica gli utenti**. Il client chiede un OpenID token al proprio homeserver e
  `fax-server` lo verifica con `/_matrix/federation/v1/openid/userinfo`. In cambio
  rilascia un JWT valido 1 ora.
- **gestisce gli account**: `users create`, `users make-user-admin`, `users deactivate` e
  `users list` vengono inviati nella admin room e il backend legge la risposta del server.
  Sono admin dell'app i membri della admin room.
- **verifica i membri** delle stanze per file e chiamate con `/joined_members`. Per
  questo il bot deve essere nella stanza. L'app lo invita da sola quando crea una
  stanza; per le stanze nate altrove c'è il pulsante «Abilita servizio». Il bot
  accetta da solo gli inviti degli utenti locali e rifiuta gli altri.

## Avvio del server (docker compose)

Requisiti DNS: `matrix.<dominio>`, `rtc.<dominio>` e `s3.<dominio>` devono puntare all'host.
Le porte da aprire sono 80, 443, 8448, 7881/tcp e 50000-50100/udp (media WebRTC).

```bash
cd deploy
cp .env.example .env          # compila DOMAIN e i segreti (openssl rand -hex 32)
docker compose up -d continuwuity
docker compose attach continuwuity   # console admin (esci con Ctrl-P Ctrl-Q)
```

Nella console di Continuwuity crea l'account di servizio e il primo amministratore:

```
users create fax-bot <BOT_PASSWORD dal file .env>
users make-user-admin @fax-bot:<dominio>
users create admin <password>
users make-user-admin @admin:<dominio>
```

Poi pubblica il client web (vedi sotto) in `deploy/web/` e avvia il resto:

```bash
docker compose up -d --build
```

Da qui in poi gli account si creano dall'app: **⚙ Amministrazione** (visibile solo agli admin).

Per ricompilare e riavviare solo il backend (`deploy/Dockerfile.server`, contesto = radice
del repo):

```bash
docker compose build fax-server
docker compose up -d fax-server
docker compose logs -f fax-server
```

Dentro la rete docker il backend ascolta su `0.0.0.0:8080`; Caddy lo espone sotto `/api`.

## Sviluppo locale

```bash
# 1. servizi (Continuwuity, LiveKit, RustFS). L'IP LAN serve a WebRTC:
#    Chrome scarta i candidati ICE di loopback.
cd deploy
LIVEKIT_NODE_IP=$(ip -4 route get 1.1.1.1 | grep -oP 'src \K[0-9.]+') \
  docker compose -f docker-compose.local.yml up -d

# 2. backend
cd .. && set -a && . deploy/local.env && set +a && cargo run -p server

# 3. client web
cd crates/app && dx serve --platform web --port 8070
```

Al primo avvio Continuwuity crea `@fax-bot` e un admin di test, `admin` / `adminpassword1`
(tramite `CONTINUWUITY_ADMIN_EXECUTE`). Nel login usa server `http://localhost:8008` e,
in «Avanzate», backend `http://localhost:8090`.

### Backend in docker (al posto di `cargo run`)

`docker-compose.local.yml` non contiene `fax-server`: l'immagine si costruisce e si avvia
a mano, con la rete dell'host per raggiungere i servizi su `localhost`.

```bash
# dalla radice del repo, con i servizi del punto 1 già avviati
docker build -f deploy/Dockerfile.server -t fax-server .
docker run --rm --name fax-server --network host --env-file deploy/local.env fax-server
```

`local.env` imposta `BIND_ADDR=127.0.0.1:8090`, quindi il backend risponde su
`http://localhost:8090` come con `cargo run`. La prima build è lenta (compilazione release
completa) e il Dockerfile non mette in cache le dipendenze: ogni modifica ricompila tutto.

## Build del client

Serve la CLI di Dioxus, nella stessa versione del crate `dioxus` nel `Cargo.lock`
(oggi 0.7.10): `cargo install dioxus-cli --version 0.7.10 --locked`.

```bash
cd crates/app
dx serve --platform desktop                  # sviluppo desktop
dx serve --platform web                      # sviluppo web
dx bundle --platform web --release           # build web → copia public/ in deploy/web/
dx bundle --platform desktop --release       # installer Windows/macOS/Linux
dx serve --platform android                  # richiede Android SDK/NDK
dx serve --platform ios                      # richiede macOS + Xcode
```

Per i pacchetti di rilascio c'è `scripts/build.sh`: senza argomenti mostra un menu,
altrimenti accetta `all`, `linux`, `windows`, `mac`, `android`, `ios`, `web` (anche più di
uno; `--debug` per una build di debug). I pacchetti finiscono in `dist/<piattaforma>/`, e
il sito web viene copiato anche in `deploy/web/`. Le piattaforme che l'host non può
compilare (mac/ios fuori da macOS, Windows senza mingw + makensis, Android senza
SDK/NDK) vengono saltate con il motivo.

Dipendenze per Linux desktop: `libwebkit2gtk-4.1-dev libgtk-3-dev libxdo-dev libssl-dev`
(oltre ai plugin GStreamer per audio e video).

Al login si indica l'URL del server (`https://matrix.<dominio>`). Il backend si
aspetta di default sullo stesso host, sotto `/api`; in «Avanzate» si può cambiare.

## Limiti noti e passi successivi

- **Chiamate nelle webview native.** I media passano da `livekit-client` (JS) dentro la
  webview. Il browser e Windows (WebView2) supportano tutto, compresa la condivisione dello
  schermo. Sugli altri sistemi:
  - **Linux**: molte distribuzioni compilano WebKitGTK senza WebRTC.
  - **macOS**: WKWebView supporta camera e microfono; la condivisione dello schermo dipende
    dalla versione.
  - **Android**: la WebView non supporta `getDisplayMedia`.
  - **iOS**: la condivisione dello schermo richiede un'estensione ReplayKit.

  Per una resa completa su mobile e Linux il passo successivo è un backend media nativo con
  il crate `livekit` (Rust SDK), cioè una seconda implementazione dell'interfaccia
  `window.faxCall`.
- **Interoperabilità.** Le chiamate non pubblicano ancora gli eventi MatrixRTC
  (`org.matrix.msc3401.call.member`), quindi non interoperano con Element Call.
  Continuwuity supporta già `[global.matrix_rtc]` e `lk-jwt-service`, se in futuro servirà.
- **Risposte della admin room.** La lettura delle risposte ai comandi `!admin` si basa sul
  testo dei messaggi del server: se Continuwuity cambia formato, va adeguata
  (`crates/server/src/homeserver.rs`).
- **Cifratura end-to-end.** È opzionale alla creazione della stanza e copre chat e bacheca.
  I file su S3 non sono cifrati end-to-end, solo protetti dal controllo di accesso.
- **Lato client.** Mancano ancora le notifiche push, la paginazione infinita della chat, le
  anteprime dei file e la verifica dei dispositivi E2EE.

[LiveKit]: https://livekit.io
