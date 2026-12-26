//! Prove degli handler contro homeserver, S3 e LiveKit finti (server axum su porta casuale).
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Router,
    body::Bytes,
    extract::State,
    http::{HeaderMap, Method, StatusCode, Uri},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};

use crate::{AppState, SharedState, calls, config::Config, files::Storage, matrix::Homeserver};

const ADMIN_ROOM: &str = "!admin:x";
const ROOM: &str = "!stanza:x";
const BOT: &str = "@fax-bot:x";
const PASSWORD: &str = "segretissima1";

/// Come risponde il server ai comandi `!admin`.
#[derive(Clone, Copy, PartialEq)]
enum Reply {
    Normal,
    Never,
    /// Dopo il tempo massimo di attesa del backend.
    Late,
    /// Prima un messaggio in risposta a un altro comando e uno falso di un altro admin.
    Others,
}

struct Fake {
    members: HashMap<String, HashSet<String>>,
    /// Stato delle stanze: (stanza, tipo) → contenuto.
    state: HashMap<(String, String), Value>,
    /// Stati a cui il homeserver risponde 500.
    broken: HashSet<String>,
    reply: Reply,
    /// Messaggi della admin room, dal più vecchio.
    messages: Vec<Value>,
    created: Vec<Value>,
    hs_calls: HashMap<String, usize>,
    objects: BTreeMap<String, String>,
    /// Oggetti che S3 non riesce a copiare o a cancellare.
    stuck: HashSet<String>,
    in_call: Vec<String>,
}

type Shared = Arc<Mutex<Fake>>;

fn dec(s: &str) -> String {
    urlencoding::decode(s).unwrap().into_owned()
}

fn query(uri: &Uri) -> HashMap<String, String> {
    url::form_urlencoded::parse(uri.query().unwrap_or_default().as_bytes())
        .into_owned()
        .collect()
}

fn ok(v: Value) -> Response {
    axum::Json(v).into_response()
}

fn fail(s: StatusCode) -> Response {
    (s, axum::Json(json!({ "errcode": "M_X", "error": "finto" }))).into_response()
}

async fn homeserver(State(f): State<Shared>, m: Method, uri: Uri, body: Bytes) -> Response {
    let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let seg: Vec<String> = uri.path().split('/').skip(1).map(dec).collect();
    let seg: Vec<&str> = seg.iter().map(String::as_str).collect();
    let mut g = f.lock().unwrap();
    *g.hs_calls
        .entry(seg.last().unwrap().to_string())
        .or_default() += 1;
    match (m.as_str(), &seg[3..]) {
        ("POST", ["login"]) => ok(json!({ "access_token": "bot" })),
        ("GET", ["openid", "userinfo"]) => ok(json!({ "sub": query(&uri)["access_token"] })),
        ("GET", ["capabilities"]) => {
            ok(json!({ "capabilities": { "m.room_versions": { "default": "12" } } }))
        }
        ("GET", ["directory", "room", _]) => ok(json!({ "room_id": ADMIN_ROOM })),
        ("GET", ["profile", _]) => ok(json!({ "displayname": "Nome" })),
        ("GET", ["rooms", room, "joined_members"]) => match g.members.get(*room) {
            Some(m) => ok(json!({ "joined":
                m.iter().map(|u| (u.clone(), json!({}))).collect::<serde_json::Map<_, _>>() })),
            None => fail(StatusCode::FORBIDDEN),
        },
        ("GET", ["rooms", room, "state", kind, key]) => {
            if g.broken.contains(*kind) {
                return fail(StatusCode::INTERNAL_SERVER_ERROR);
            }
            let kind = if key.is_empty() {
                kind.to_string()
            } else {
                format!("{kind}|{key}")
            };
            match g.state.get(&(room.to_string(), kind)) {
                Some(v) => ok(v.clone()),
                None => fail(StatusCode::NOT_FOUND),
            }
        }
        ("POST", ["rooms", _, "invite"]) => ok(json!({})),
        ("POST", ["createRoom"]) => {
            g.created.push(body);
            ok(json!({ "room_id": "!canale:x" }))
        }
        ("PUT", ["rooms", _, "send", _, _]) => {
            let id = format!("$cmd{}", g.messages.len());
            let text = body["body"].as_str().unwrap().to_string();
            g.messages.push(message(&id, BOT, &text, None));
            let reply = message(
                &format!("{id}-r"),
                "@conduit:x",
                &server_reply(&text),
                Some(&id),
            );
            match g.reply {
                Reply::Never => {}
                Reply::Normal => g.messages.push(reply),
                Reply::Others => {
                    let falsa = "Command failed with error:\n```\nfalsa\n```";
                    g.messages.push(message("$f", "@mod:x", falsa, Some(&id)));
                    g.messages
                        .push(message("$a", "@conduit:x", falsa, Some("$altro")));
                    g.messages.push(reply);
                }
                Reply::Late => {
                    let f = f.clone();
                    tokio::spawn(async move {
                        tokio::time::sleep(Duration::from_millis(1600)).await;
                        f.lock().unwrap().messages.push(reply);
                    });
                }
            }
            ok(json!({ "event_id": id }))
        }
        ("GET", ["rooms", _, "messages"]) => {
            let chunk: Vec<Value> = g.messages.iter().rev().take(20).cloned().collect();
            ok(json!({ "chunk": chunk }))
        }
        ("PUT", ["rooms", _, "redact", event, _]) => {
            for ev in &mut g.messages {
                if ev["event_id"] == *event {
                    ev["content"] = json!({});
                }
            }
            ok(json!({}))
        }
        other => panic!("homeserver finto: {other:?}"),
    }
}

fn message(id: &str, sender: &str, body: &str, reply_to: Option<&str>) -> Value {
    let mut content = json!({ "msgtype": "m.text", "body": body });
    if let Some(r) = reply_to {
        content["m.relates_to"] = json!({ "m.in_reply_to": { "event_id": r } });
    }
    json!({ "type": "m.room.message", "event_id": id, "sender": sender, "content": content })
}

fn server_reply(cmd: &str) -> String {
    let w: Vec<&str> = cmd.split(' ').collect();
    match w[2] {
        "list" => "Found 3 local user account(s):\n```\n@b:x\n@a:x\n@fax-bot:x\n```".into(),
        "create" => format!("Created user @{}:x with password `{}`", w[3], w[4]),
        "reset-password" => format!("Boh: `{}`", w[4]),
        _ => "Command failed with error:\n```\nsconosciuto\n```".into(),
    }
}

async fn s3(State(f): State<Shared>, m: Method, uri: Uri, h: HeaderMap, body: Bytes) -> Response {
    let xml = |s: StatusCode, x: String| (s, [("content-type", "application/xml")], x);
    let err = |s: StatusCode, code: &str| {
        xml(
            s,
            format!("<Error><Code>{code}</Code><Message>finto</Message></Error>"),
        )
        .into_response()
    };
    let key = dec(uri.path().strip_prefix("/fax").unwrap())
        .trim_start_matches('/')
        .to_string();
    let q = query(&uri);
    let mut g = f.lock().unwrap();
    match m.as_str() {
        "DELETE" => {
            g.objects.remove(&key);
            StatusCode::NO_CONTENT.into_response()
        }
        "HEAD" if g.stuck.contains(&key) => StatusCode::FORBIDDEN.into_response(),
        "HEAD" if g.objects.contains_key(&key) => StatusCode::OK.into_response(),
        "HEAD" => StatusCode::NOT_FOUND.into_response(),
        "GET" => {
            let prefix = &q["prefix"];
            let list: Vec<String> = g
                .objects
                .keys()
                .filter(|k| k.starts_with(prefix))
                // Con il delimitatore, ciò che sta più in basso si riduce alla sua cartella.
                .map(|k| match k[prefix.len()..].split_once('/') {
                    Some((dir, _)) if q.contains_key("delimiter") => {
                        format!("<CommonPrefixes><Prefix>{prefix}{dir}/</Prefix></CommonPrefixes>")
                    }
                    _ => format!("<Contents><Key>{k}</Key><Size>1</Size></Contents>"),
                })
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect();
            xml(
                StatusCode::OK,
                format!(
                    "<ListBucketResult><KeyCount>{}</KeyCount><IsTruncated>false</IsTruncated>{}</ListBucketResult>",
                    list.len(),
                    list.concat()
                ),
            )
            .into_response()
        }
        "PUT" => {
            let Some(src) = h.get("x-amz-copy-source") else {
                g.objects.insert(key, String::new());
                return StatusCode::OK.into_response();
            };
            let src = dec(src.to_str().unwrap());
            let src = src.strip_prefix("fax/").unwrap();
            if g.stuck.contains(src) {
                return err(StatusCode::FORBIDDEN, "AccessDenied");
            }
            let Some(v) = g.objects.get(src).cloned() else {
                return err(StatusCode::NOT_FOUND, "NoSuchKey");
            };
            g.objects.insert(key, v);
            xml(
                StatusCode::OK,
                "<CopyObjectResult><ETag>x</ETag></CopyObjectResult>".into(),
            )
            .into_response()
        }
        "POST" => {
            let body = String::from_utf8(body.to_vec()).unwrap();
            let mut out = String::new();
            for k in body
                .split("<Key>")
                .skip(1)
                .map(|s| s.split("</Key>").next().unwrap())
            {
                if g.stuck.contains(k) {
                    out += &format!("<Error><Key>{k}</Key><Code>AccessDenied</Code></Error>");
                } else {
                    g.objects.remove(k);
                }
            }
            xml(
                StatusCode::OK,
                format!("<DeleteResult>{out}</DeleteResult>"),
            )
            .into_response()
        }
        other => panic!("S3 finto: {other} {uri}"),
    }
}

async fn livekit(State(f): State<Shared>, uri: Uri, body: Bytes) -> Response {
    let body: Value = serde_json::from_slice(&body).unwrap();
    let mut g = f.lock().unwrap();
    match uri.path().rsplit('/').next().unwrap() {
        "ListRooms" => ok(json!({ "rooms": [{ "name": ROOM }] })),
        "ListParticipants" => {
            let p: Vec<Value> = g.in_call.iter().map(|i| json!({ "identity": i })).collect();
            ok(json!({ "participants": p }))
        }
        "RemoveParticipant" => {
            g.in_call.retain(|i| body["identity"] != **i);
            ok(json!({}))
        }
        "GetParticipant" => ok(json!({ "tracks": [] })),
        other => panic!("LiveKit finto: {other}"),
    }
}

async fn serve(app: Router) -> String {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    url
}

struct Env {
    fake: Shared,
    st: SharedState,
    url: String,
    http: reqwest::Client,
}

async fn env() -> Env {
    env_with(|_| {}).await
}

async fn env_with(change: impl FnOnce(&mut Config)) -> Env {
    let set = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<HashSet<_>>();
    let levels = json!({ "users": { "@mod:x": 50, "@ospite:x": -10 }, "events_default": -10 });
    let create = json!({ "sender": "@capo:x", "content": { "room_version": "12" } });
    let fake: Shared = Arc::new(Mutex::new(Fake {
        members: HashMap::from([
            (ADMIN_ROOM.into(), set(&[BOT, "@admin:x"])),
            (
                ROOM.into(),
                set(&[BOT, "@capo:x", "@mod:x", "@membro:x", "@ospite:x"]),
            ),
        ]),
        state: HashMap::from([
            ((ROOM.into(), "m.room.create".into()), create),
            ((ROOM.into(), "m.room.power_levels".into()), levels),
        ]),
        broken: HashSet::new(),
        reply: Reply::Normal,
        messages: Vec::new(),
        created: Vec::new(),
        hs_calls: HashMap::new(),
        objects: BTreeMap::new(),
        stuck: HashSet::new(),
        in_call: Vec::new(),
    }));
    let s3_url = serve(Router::new().fallback(s3).with_state(fake.clone())).await;
    let lk_url = serve(Router::new().fallback(livekit).with_state(fake.clone())).await;
    let mut cfg = Config {
        bind_addr: String::new(),
        homeserver_url: serve(Router::new().fallback(homeserver).with_state(fake.clone())).await,
        server_name: "x".into(),
        bot_user: "fax-bot".into(),
        bot_password: "p".into(),
        admin_room_alias: "#admins:x".into(),
        jwt_secret: "s".repeat(32),
        s3_endpoint: s3_url.clone(),
        s3_public_endpoint: s3_url,
        s3_region: "us-east-1".into(),
        s3_bucket: "fax".into(),
        s3_access_key: "k".into(),
        s3_secret_key: "k".into(),
        s3_cors_origins: vec!["*".into()],
        livekit_url: "ws://x".into(),
        livekit_api_url: lk_url,
        livekit_api_key: "k".into(),
        livekit_api_secret: "s".repeat(32),
        klipy_api_key: None,
        klipy_api_url: String::new(),
        puter_auth_token: None,
        puter_api_url: String::new(),
        puter_image_model: "m".into(),
        puter_chat_model: None,
        max_file_bytes: 0,
        room_quota_bytes: 0,
    };
    change(&mut cfg);
    let st: SharedState = Arc::new(AppState {
        hs: Arc::new(Homeserver::new(&cfg)),
        storage: Storage::new(&cfg),
        http: reqwest::Client::new(),
        calls: Default::default(),
        revoked: Default::default(),
        limits: Default::default(),
        usage: Default::default(),
        cfg,
    });
    let url = serve(crate::router(st.clone())).await;
    Env {
        fake,
        st,
        url,
        http: reqwest::Client::new(),
    }
}

impl Env {
    /// Sessione dell'utente (nel homeserver finto il token OpenID è l'MXID stesso).
    async fn login(&self, user: &str) -> String {
        let (s, v) = self
            .call(
                "",
                "POST",
                "/session",
                Some(json!({ "openid_token": user })),
            )
            .await;
        assert_eq!(s, 200, "{v}");
        v["token"].as_str().unwrap().to_string()
    }

    async fn call(&self, token: &str, m: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        let mut req = self
            .http
            .request(m.parse().unwrap(), format!("{}/api{path}", self.url));
        if !token.is_empty() {
            req = req.bearer_auth(token);
        }
        if let Some(b) = body {
            req = req.json(&b);
        }
        let res = req.send().await.unwrap();
        let status = res.status().as_u16();
        (status, res.json().await.unwrap_or(Value::Null))
    }

    /// Chiama una rotta della stanza.
    async fn room(&self, token: &str, m: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        let path = format!("/rooms/{}{path}", urlencoding::encode(ROOM));
        self.call(token, m, &path, body).await
    }

    fn fake(&self) -> std::sync::MutexGuard<'_, Fake> {
        self.fake.lock().unwrap()
    }

    fn put_objects(&self, paths: &[&str]) {
        for p in paths {
            self.fake().objects.insert(key(p), p.to_string());
        }
    }

    /// Percorsi presenti nella cartella della stanza.
    fn objects(&self) -> Vec<String> {
        let root = key("");
        let g = self.fake();
        g.objects
            .keys()
            .map(|k| k.strip_prefix(&root).unwrap().to_string())
            .collect()
    }
}

fn key(path: &str) -> String {
    format!("rooms/{}/{path}", urlencoding::encode(ROOM))
}

#[tokio::test]
async fn permessi_per_rotta_e_ruolo() {
    let e = env().await;
    e.put_objects(&["a.txt"]);
    let users = [
        "@estraneo:x",
        "@ospite:x",
        "@membro:x",
        "@mod:x",
        "@admin:x",
    ];
    let mut tokens = vec![String::new()];
    for u in users {
        tokens.push(e.login(u).await);
    }
    let mute = json!({ "identity": "@membro:x|1" });
    // Attesi: anonimo, estraneo, ospite, membro, moderatore, admin (che non è nella stanza).
    #[rustfmt::skip]
    let room_routes = [
        ("GET", "/files", None, [401, 403, 200, 200, 200, 403]),
        ("GET", "/files/download-url?path=a.txt", None, [401, 403, 200, 200, 200, 403]),
        ("POST", "/files/upload-url", Some(json!({ "path": "b" })), [401, 403, 403, 200, 200, 403]),
        ("POST", "/files/upload-url", Some(json!({ "path": "__chat/b" })), [401, 403, 200, 200, 200, 403]),
        ("POST", "/files/upload-url", Some(json!({ "path": "__posts/b" })), [401, 403, 403, 200, 200, 403]),
        ("DELETE", "/files?path=__chat/n", None, [401, 403, 403, 403, 204, 403]),
        ("DELETE", "/files?path=__posts/", None, [401, 403, 403, 403, 204, 403]),
        ("DELETE", "/files?path=n", None, [401, 403, 403, 204, 204, 403]),
        ("POST", "/files/rename", Some(json!({ "from": "manca", "to": "x" })), [401, 403, 403, 404, 404, 403]),
        ("POST", "/call-token", None, [401, 403, 200, 200, 200, 403]),
        ("GET", "/call-participants", None, [401, 403, 200, 200, 200, 403]),
        ("POST", "/invites", Some(json!({ "ttl": 3600 })), [401, 403, 403, 200, 200, 403]),
        ("POST", "/channels", Some(json!({ "name": "c" })), [401, 403, 403, 403, 200, 403]),
        ("POST", "/call/mute", Some(mute), [401, 403, 403, 400, 200, 403]),
    ];
    for (m, path, body, want) in room_routes {
        for (t, want) in tokens.iter().zip(want) {
            let got = e.room(t, m, path, body.clone()).await;
            assert_eq!(got.0, want, "{m} {path}: {got:?}");
        }
    }
    #[rustfmt::skip]
    let routes = [
        // Senza token Puter.
        ("POST", "/ai/image", [401, 400, 400, 400, 400, 400]),
        ("POST", "/ai/ask", [401, 400, 400, 400, 400, 400]),
        ("POST", "/ai/speech", [401, 400, 400, 400, 400, 400]),
        ("GET", "/users", [401, 200, 200, 200, 200, 200]),
        ("GET", "/admin/users", [401, 403, 403, 403, 403, 200]),
        ("POST", "/admin/users/@fax-bot:x/deactivate", [401, 403, 403, 403, 403, 400]),
    ];
    for (m, path, want) in routes {
        for (t, want) in tokens.iter().zip(want) {
            let body = path
                .starts_with("/ai/")
                .then(|| json!({ "prompt": "gatto" }));
            let got = e.call(t, m, path, body).await;
            assert_eq!(got.0, want, "{m} {path}: {got:?}");
        }
    }
    // Admin revocato: il JWT lo dice ancora admin, la admin room no.
    e.fake()
        .members
        .get_mut(ADMIN_ROOM)
        .unwrap()
        .remove("@admin:x");
    assert_eq!(e.call(&tokens[5], "GET", "/admin/users", None).await.0, 403);
}

#[tokio::test]
async fn password_mai_in_risposte_o_admin_room() {
    let e = env().await;
    let admin = e.login("@admin:x").await;
    let visible = |e: &Env| {
        e.fake()
            .messages
            .iter()
            .any(|m| m.to_string().contains(PASSWORD))
    };
    let user = json!({ "username": "nuovo", "password": PASSWORD, "displayname": null });

    e.fake().reply = Reply::Others;
    let (s, v) = e
        .call(&admin, "POST", "/admin/users", Some(user.clone()))
        .await;
    assert_eq!(s, 201, "la risposta giusta tra quelle di altri: {v}");
    assert!(!visible(&e));

    // Risposta non riconosciuta, con la password dentro.
    e.fake().reply = Reply::Normal;
    let body = json!({ "password": PASSWORD, "logout": false });
    let (s, v) = e
        .call(&admin, "POST", "/admin/users/@a:x/password", Some(body))
        .await;
    assert_eq!(s, 400);
    assert!(!v.to_string().contains(PASSWORD) && !visible(&e));

    // Nessuna risposta in tempo: errore generico, e la risposta tardiva viene redatta.
    e.fake().reply = Reply::Late;
    let (s, v) = e.call(&admin, "POST", "/admin/users", Some(user)).await;
    assert_eq!(s, 502);
    assert!(!v.to_string().contains("users create"), "{v}");
    tokio::time::sleep(Duration::from_millis(1800)).await;
    let last = e.fake().messages.last().cloned().unwrap();
    assert!(last["event_id"].as_str().unwrap().ends_with("-r"));
    assert!(!visible(&e));
}

#[tokio::test]
async fn rubrica_un_solo_comando_per_richieste_simultanee() {
    let e = env().await;
    let t = e.login("@membro:x").await;
    let all = (0..10).map(|_| e.call(&t, "GET", "/users", None));
    let mut first = None;
    for (s, v) in futures_join(all).await {
        assert_eq!(s, 200);
        assert_eq!(*first.get_or_insert(v.clone()), v);
    }
    let names: Vec<_> = first.unwrap().as_array().unwrap().clone();
    assert_eq!(names[0]["user_id"], "@a:x", "ordine dell'elenco");
    assert_eq!(names[0]["displayname"], "Nome");
    assert_eq!(e.fake().messages.len(), 2, "un comando e la sua risposta");

    e.fake().reply = Reply::Never;
    assert_eq!(e.call(&t, "GET", "/users", None).await.0, 200, "in memoria");
    let admin = e.login("@admin:x").await;
    let fresh = e.call(&admin, "GET", "/admin/users", None).await;
    assert_eq!(fresh.0, 502, "il pannello rilegge sempre");
}

/// Attende insieme più future dello stesso tipo.
async fn futures_join<F: Future>(all: impl Iterator<Item = F>) -> Vec<F::Output> {
    let mut all: Vec<_> = all.map(|f| (Box::pin(f), None)).collect();
    std::future::poll_fn(|cx| {
        let mut ready = true;
        for (f, out) in &mut all {
            if out.is_none() {
                match f.as_mut().poll(cx) {
                    std::task::Poll::Ready(v) => *out = Some(v),
                    std::task::Poll::Pending => ready = false,
                }
            }
        }
        if ready {
            std::task::Poll::Ready(())
        } else {
            std::task::Poll::Pending
        }
    })
    .await;
    all.into_iter().map(|(_, o)| o.unwrap()).collect()
}

#[tokio::test]
async fn membri_in_memoria() {
    let e = env().await;
    let t = e.login("@membro:x").await;
    let reads = |e: &Env| {
        e.fake()
            .hs_calls
            .get("joined_members")
            .copied()
            .unwrap_or(0)
    };
    let before = reads(&e);
    for _ in 0..5 {
        assert_eq!(e.room(&t, "GET", "/call-participants", None).await.0, 200);
    }
    assert_eq!(reads(&e), before + 1);
    // Chi è appena entrato non viene respinto da un elenco vecchio.
    let new = e.login("@nuovo:x").await;
    e.fake()
        .members
        .get_mut(ROOM)
        .unwrap()
        .insert("@nuovo:x".into());
    assert_eq!(e.room(&new, "GET", "/call-participants", None).await.0, 200);
    // Un'uscita vista dalla sync vale subito.
    e.fake().members.get_mut(ROOM).unwrap().remove("@membro:x");
    e.st.hs.forget_members(ROOM);
    assert_eq!(e.room(&t, "GET", "/call-participants", None).await.0, 403);
}

#[tokio::test]
async fn link_e_permessi_cambiati() {
    let e = env().await;
    let (m, new) = (e.login("@membro:x").await, e.login("@nuovo:x").await);
    let link = |v: Value| format!("/invites/{}/accept", v["token"].as_str().unwrap());
    let ttl = Some(json!({ "ttl": 3600 }));
    let accept = link(e.room(&m, "POST", "/invites", ttl).await.1);
    assert_eq!(e.call(&new, "POST", &accept, None).await.0, 200);

    let member = (ROOM.to_string(), "m.room.member|@nuovo:x".to_string());
    let left = |by: &str, ts: u64| json!({ "sender": by, "origin_server_ts": ts, "content": { "membership": "leave" } });
    e.fake()
        .state
        .insert(member.clone(), left("@mod:x", u64::MAX));
    let res = e.call(&new, "POST", &accept, None).await;
    assert_eq!(res.0, 400, "espulso dopo il link: {res:?}");
    e.fake().state.insert(member.clone(), left("@mod:x", 1));
    assert_eq!(e.call(&new, "POST", &accept, None).await.0, 200, "prima");
    e.fake().state.insert(member, left("@nuovo:x", u64::MAX));
    assert_eq!(e.call(&new, "POST", &accept, None).await.0, 200, "da sé");

    let levels = (ROOM.to_string(), "m.room.power_levels".to_string());
    e.fake().state.get_mut(&levels).unwrap()["invite"] = json!(50);
    let res = e.call(&new, "POST", &accept, None).await;
    assert_eq!(res.0, 400, "chi l'ha creato non può più invitare: {res:?}");
}

#[tokio::test]
async fn canale_solo_se_la_cifratura_e_nota() {
    let e = env().await;
    let t = e.login("@mod:x").await;
    let body = Some(json!({ "name": "c" }));
    e.fake().broken.insert("m.room.encryption".into());
    assert_eq!(e.room(&t, "POST", "/channels", body.clone()).await.0, 502);
    assert!(e.fake().created.is_empty());

    e.fake().broken.clear();
    let enc = json!({ "algorithm": "m.megolm.v1.aes-sha2" });
    e.fake()
        .state
        .insert((ROOM.into(), "m.room.encryption".into()), enc);
    assert_eq!(e.room(&t, "POST", "/channels", body).await.0, 200);
    let created = e.fake().created[0].clone();
    assert!(created["initial_state"].to_string().contains("megolm"));
    let levels = &created["power_level_content_override"];
    assert_eq!(levels["users"]["@capo:x"], 100);
    assert_eq!(levels["users"].get(BOT), None);
}

#[tokio::test]
async fn rinomina_annullata_se_una_copia_fallisce() {
    let e = env().await;
    let t = e.login("@membro:x").await;
    let names: Vec<String> = (0..30).map(|i| format!("dir/f{i:02}")).collect();
    let paths: Vec<&str> = names.iter().map(String::as_str).collect();
    e.put_objects(&paths);
    e.fake().stuck.insert(key("dir/f20"));
    let body = Some(json!({ "from": "dir/", "to": "nuova" }));
    let res = e.room(&t, "POST", "/files/rename", body.clone()).await;
    assert_eq!(res.0, 502, "{res:?}");
    assert_eq!(e.objects(), names, "originali intatti e nessuna copia");
    e.fake().stuck.clear();
    assert_eq!(e.room(&t, "POST", "/files/rename", body).await.0, 204);
    assert!(e.objects().iter().all(|p| p.starts_with("nuova/")));
    assert_eq!(e.objects().len(), 30);
}

#[tokio::test]
async fn rinomina_di_un_file_senza_anteprime() {
    let e = env().await;
    let t = e.login("@membro:x").await;
    e.put_objects(&["a.png", ".thumbs/a.png.webp", "c.png"]);
    let ren = |from: &str, to: &str| Some(json!({ "from": from, "to": to }));
    let go = |b| e.room(&t, "POST", "/files/rename", b);
    assert_eq!(go(ren("a.png", "b.png")).await.0, 204);
    assert_eq!(e.objects(), [".thumbs/b.png.webp", "b.png", "c.png"]);
    assert_eq!(go(ren("b.png", "c.png")).await.0, 409);
    assert_eq!(go(ren("manca", "x")).await.0, 404);
    // Un errore di S3 non vuol dire «nome libero».
    e.fake().stuck.insert(key("d.png"));
    assert_eq!(go(ren("b.png", "d.png")).await.0, 502);
}

#[tokio::test]
async fn suoni_di_chi_li_carica() {
    let e = env().await;
    let (capo, mod_, membro) = (
        e.login("@capo:x").await,
        e.login("@mod:x").await,
        e.login("@membro:x").await,
    );
    let up = |t: &str, p: &str| {
        let (e, t, body) = (&e, t.to_string(), json!({ "path": p }));
        async move { e.room(&t, "POST", "/files/upload-url", Some(body)).await.0 }
    };
    let ren = |t: &str, from: &str, to: &str| {
        let body = json!({ "from": format!("__soundboard/{from}"), "to": to });
        let (e, t) = (&e, t.to_string());
        async move { e.room(&t, "POST", "/files/rename", Some(body)).await.0 }
    };
    let del = |t: &str, p: &str| {
        let (e, t, path) = (&e, t.to_string(), format!("/files?path=__soundboard/{p}"));
        async move { e.room(&t, "DELETE", &path, None).await.0 }
    };
    // Il client carica il file con l'URL ricevuto: qui lo si aggiunge a mano.
    assert_eq!(up(&membro, "__soundboard/a.mp3").await, 200);
    e.put_objects(&["__soundboard/a.mp3", "__soundboard/vecchio.mp3"]);

    let (_, v) = e
        .room(&membro, "GET", "/files?path=__soundboard/", None)
        .await;
    let owner = |v: &Value, name: &str| {
        let l = v["entries"].as_array().unwrap();
        let f = l.iter().find(|f| f["name"] == name);
        f.unwrap_or_else(|| panic!("{name}: {v}"))["owner"].clone()
    };
    assert_eq!(owner(&v, "a.mp3"), "@membro:x");
    assert_eq!(v["entries"].as_array().unwrap().len(), 2, "solo i suoni");
    assert_eq!(owner(&v, "vecchio.mp3"), Value::Null);

    // Un moderatore non è né chi l'ha caricato né un proprietario.
    assert_eq!(up(&mod_, "__soundboard/a.mp3").await, 403, "sostituzione");
    assert_eq!(ren(&mod_, "a.mp3", "__soundboard/b.mp3").await, 403);
    assert_eq!(del(&mod_, "a.mp3").await, 403);
    assert_eq!(del(&membro, "vecchio.mp3").await, 403, "caricato da ignoti");
    assert_eq!(del(&mod_, "").await, 403, "tutta la cartella");
    // Nessuno si attribuisce un suono scrivendo tra i dati dei proprietari.
    let falso = "__soundboard/.owners/vecchio.mp3/%40mod%3Ax";
    assert_eq!(up(&mod_, falso).await, 400);
    let dir = Some(json!({ "path": "__soundboard/.owners/vecchio.mp3/x" }));
    assert_eq!(e.room(&mod_, "POST", "/folders", dir).await.0, 400);
    assert_eq!(ren(&membro, "a.mp3", "a.mp3").await, 400, "fuori");

    // La rinomina conserva chi l'ha caricato, anche se la fa il proprietario della stanza.
    assert_eq!(ren(&capo, "a.mp3", "__soundboard/b.mp3").await, 204);
    assert_eq!(ren(&membro, "b.mp3", "__soundboard/c.mp3").await, 204);
    assert_eq!(up(&membro, "__soundboard/c.mp3").await, 200, "sostituzione");
    assert_eq!(del(&membro, "c.mp3").await, 204);
    assert_eq!(del(&capo, "vecchio.mp3").await, 204);
    assert_eq!(e.objects(), [""; 0], "nessun resto");

    // Un nome liberato è di chi lo ricarica.
    assert_eq!(up(&membro, "__soundboard/d.mp3").await, 200);
    assert_eq!(up(&mod_, "__soundboard/d.mp3").await, 200);
    e.put_objects(&["__soundboard/d.mp3"]);
    assert_eq!(del(&membro, "d.mp3").await, 403);
    assert_eq!(del(&mod_, "d.mp3").await, 204);
}

#[tokio::test]
async fn cancellazione_parziale_segnalata() {
    let e = env().await;
    let t = e.login("@membro:x").await;
    e.put_objects(&["dir/a", "dir/b", "dir/c"]);
    e.fake().stuck.insert(key("dir/b"));
    let res = e.room(&t, "DELETE", "/files?path=dir/", None).await;
    assert_eq!(res.0, 502);
    assert!(
        !res.1.to_string().contains("dir/b"),
        "dettagli solo nei log"
    );
    assert_eq!(e.objects(), ["dir/b"]);
}

#[tokio::test]
async fn chiamata_senza_chi_non_e_membro() {
    let e = env().await;
    e.fake().in_call = ["@membro:x|1", "@via:x|2", "@via:x|3", "@mod:x|4"]
        .map(String::from)
        .into();
    calls::remove_strangers(&e.st).await.unwrap();
    assert_eq!(e.fake().in_call, ["@membro:x|1", "@mod:x|4"]);
    calls::remove_user(&e.st, ROOM, "@membro:x").await;
    assert_eq!(e.fake().in_call, ["@mod:x|4"]);
}

#[tokio::test]
async fn homeserver_spento_senza_dettagli() {
    let e = env().await;
    let mut cfg = e.st.cfg.clone();
    cfg.homeserver_url = "http://127.0.0.1:1".into();
    let hs = Homeserver::new(&cfg);
    let err = hs.openid_userinfo("tokensegreto").await.unwrap_err();
    assert!(!err.to_string().contains("tokensegreto") && !err.to_string().contains("127.0.0.1"));
    let body = err.into_response();
    assert_eq!(body.status(), 502);
}

#[tokio::test]
async fn sessioni_revocate() {
    let e = env().await;
    let (a, m) = (e.login("@admin:x").await, e.login("@membro:x").await);
    assert_eq!(e.call(&m, "GET", "/users", None).await.0, 200);
    let body = Some(json!({ "password": PASSWORD, "logout": true }));
    e.call(&a, "POST", "/admin/users/@membro:x/password", body)
        .await;
    assert_eq!(e.call(&m, "GET", "/users", None).await.0, 401);
    assert_eq!(
        e.call(&a, "GET", "/users", None).await.0,
        200,
        "gli altri no"
    );
    // Un token emesso dopo (il secondo seguente) vale.
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let m = e.login("@membro:x").await;
    assert_eq!(e.call(&m, "GET", "/users", None).await.0, 200);
}

#[tokio::test]
async fn spazio_e_dimensione_massimi() {
    let e = env_with(|c| {
        c.room_quota_bytes = 2; // nel S3 finto ogni oggetto pesa 1 byte
        c.max_file_bytes = 20 << 20;
    })
    .await;
    let t = e.login("@membro:x").await;
    let up = || {
        e.room(
            &t,
            "POST",
            "/files/upload-url",
            Some(json!({ "path": "c" })),
        )
    };
    e.put_objects(&["a"]);
    assert_eq!(up().await.0, 200);
    e.put_objects(&["b", "d"]);
    let (e, t) = (&e, &t);
    let del = |p: &str| {
        let path = format!("/files?path={p}");
        async move { e.room(t, "DELETE", &path, None).await.0 }
    };
    assert_eq!(del("d").await, 204); // azzera anche il conteggio in memoria
    let res = up().await;
    assert_eq!(res.0, 400, "{res:?}");
    assert_eq!(del("b").await, 204);
    assert_eq!(up().await.0, 200);
    let parts = |n: i32| json!({ "path": "c", "upload_id": "u", "numbers": [n] });
    let urls = |n| e.room(t, "POST", "/files/multipart/part-urls", Some(parts(n)));
    assert_eq!(urls(4).await.0, 200);
    assert_eq!(urls(6).await.0, 400);
}

#[tokio::test]
async fn immagine_generata() {
    const PNG: &[u8] = b"\x89PNG\r\n\x1a\nresto";
    // Puter finto: l'esito dipende dalla descrizione.
    let puter = Router::new().fallback(|h: HeaderMap, body: Bytes| async move {
        assert_eq!(h["authorization"], "Bearer segreto");
        let v: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v["interface"], "puter-image-generation");
        assert_eq!(v["args"]["model"], "m");
        match v["args"]["prompt"].as_str().unwrap() {
            "byte" => PNG.into_response(),
            "data" => {
                use base64::Engine;
                let b = base64::engine::general_purpose::STANDARD.encode(PNG);
                let src = format!("data:image/png;base64,{b}");
                axum::Json(json!({ "success": true, "result": src })).into_response()
            }
            "interno" => axum::Json(json!({ "result": "http://127.0.0.1/a.png" })).into_response(),
            "html" => "<html>".into_response(),
            _ => axum::Json(json!({ "success": false, "error": { "code": "insufficient_funds" } }))
                .into_response(),
        }
    });
    let url = serve(puter).await;
    let e = env_with(|c| {
        c.puter_auth_token = Some("segreto".into());
        c.puter_api_url = url;
    })
    .await;
    let t = e.login("@membro:x").await;
    let ask = |t: String, prompt: &str| {
        e.http
            .post(format!("{}/api/ai/image", e.url))
            .bearer_auth(t)
            .json(&json!({ "prompt": prompt }))
            .send()
    };
    for p in ["byte", "data"] {
        let res = ask(t.clone(), p).await.unwrap();
        assert_eq!(res.status(), 200, "{p}");
        assert_eq!(res.headers()["content-type"], "image/png");
        assert_eq!(res.bytes().await.unwrap(), PNG);
    }
    assert_eq!(ask(t.clone(), " ").await.unwrap().status(), 400); // non conta nel limite
    assert_eq!(ask(t.clone(), "interno").await.unwrap().status(), 502);
    assert_eq!(ask(t.clone(), "html").await.unwrap().status(), 502);
    assert_eq!(ask(t.clone(), "credito").await.unwrap().status(), 409);
    assert_eq!(ask(t, "byte").await.unwrap().status(), 429);
    let other = e.login("@mod:x").await;
    assert_eq!(ask(other, "byte").await.unwrap().status(), 200);
}

#[tokio::test]
async fn domanda_e_voce() {
    let puter = Router::new().fallback(|body: Bytes| async move {
        let v: Value = serde_json::from_slice(&body).unwrap();
        if v["interface"] == "puter-tts" {
            assert_eq!(v["args"]["text"], "ciao");
            return b"ID3audio".into_response();
        }
        assert_eq!(v["interface"], "puter-chat-completion");
        assert_eq!(v["args"]["model"], "chat");
        assert_eq!(v["args"]["messages"][1]["content"], "ciao");
        let msg = json!({ "role": "assistant", "content": "Ciao a te" });
        axum::Json(json!({ "success": true, "result": { "message": msg } })).into_response()
    });
    let url = serve(puter).await;
    let e = env_with(|c| {
        c.puter_auth_token = Some("segreto".into());
        c.puter_api_url = url;
        c.puter_chat_model = Some("chat".into());
    })
    .await;
    let t = e.login("@membro:x").await;
    let ask = |path: &'static str, p: String| {
        let (e, t) = (&e, &t);
        async move { e.call(t, "POST", path, Some(json!({ "prompt": p }))).await }
    };
    let got = ask("/ai/ask", " ciao ".into()).await;
    assert_eq!(got, (200, json!({ "text": "Ciao a te" })));
    assert_eq!(ask("/ai/speech", "ciao".into()).await.0, 200);
    let long = "a".repeat(shared::AI_SPEECH_MAX + 1);
    assert_eq!(ask("/ai/speech", long).await.0, 400);
}
