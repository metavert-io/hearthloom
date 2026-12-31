//! A STAND-IN FOR SLACK on this machine, for the tests and (as
//! `examples/fake-slack.rs`) for trying the whole thing with a real daemon:
//! the Web API's few methods and a Socket Mode socket. It checks what Slack
//! checks, keeps what it was sent, and fails when told to. It never talks to
//! anyone.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::sync::mpsc::{unbounded_channel, UnboundedSender};
use tokio_tungstenite::tungstenite::Message as Frame;

pub const TEAM: &str = "T0HEARTH";
pub const BOT_USER: &str = "U0BOT";
pub const OWNER: &str = "U0OWNER";
pub const DM: &str = "D0OWNER";
const SCOPES: &str = "chat:write,im:history,im:read,groups:history,groups:read";

/// The made-up tokens it takes. Put together here, never written out whole: a
/// secret scanner can't tell a made-up one from a real one.
pub fn made_up(kind: &str) -> String {
    format!("{kind}-{}", "invented")
}

pub fn bot_token() -> String {
    made_up("xoxb")
}

pub fn app_token() -> String {
    made_up("xapp")
}

/// How the next `chat.postMessage` goes wrong.
#[derive(Debug, Clone)]
pub enum Fail {
    /// 429, with this Retry-After.
    Rate(u64),
    /// An HTTP status; nothing is taken.
    Status(u16),
    /// The message is taken, and the answer lost.
    Swallow,
    /// Slack's own error code.
    Error(String),
}

#[derive(Default)]
pub struct World {
    pub posts: Vec<Value>,
    pub fails: VecDeque<Fail>,
    /// Private channels: id → (name, members).
    pub channels: BTreeMap<String, (String, Vec<String>)>,
    /// Every method called, in order.
    pub calls: Vec<String>,
    /// The envelopes acknowledged.
    pub acks: Vec<String>,
    /// How many sockets were opened, and those open now.
    pub opened: usize,
    sockets: BTreeMap<usize, UnboundedSender<Value>>,
    /// The tokens are refused.
    pub revoked: bool,
    clock: u64,
    events: u64,
}

#[derive(Clone)]
pub struct Fake {
    pub world: Arc<Mutex<World>>,
    /// The Web API's address (`HEARTHLOOM_SLACK_API_URL`).
    pub base: String,
    socket: String,
}

impl Fake {
    /// `port` 0: any.
    pub async fn start(port: u16) -> Fake {
        let web = tokio::net::TcpListener::bind(("127.0.0.1", port))
            .await
            .unwrap();
        let ws = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut world = World::default();
        let two = |other: &[&str]| -> Vec<String> {
            [BOT_USER, OWNER]
                .iter()
                .chain(other)
                .map(|s| s.to_string())
                .collect()
        };
        world
            .channels
            .insert("C0SCOUT".into(), ("scout-reports".into(), two(&[])));
        world
            .channels
            .insert("C0TEAM".into(), ("the-team".into(), two(&["U0OTHER"])));
        let fake = Fake {
            world: Arc::new(Mutex::new(world)),
            base: format!("http://{}/api", web.local_addr().unwrap()),
            socket: format!("ws://{}/link?ticket=invented", ws.local_addr().unwrap()),
        };
        let app = Router::new()
            .route("/api/{method}", post(method))
            .route("/control", get(look).post(control))
            .with_state(fake.clone());
        tokio::spawn(async move { axum::serve(web, app).await.unwrap() });
        let at = fake.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = ws.accept().await {
                tokio::spawn(at.clone().socket(stream));
            }
        });
        fake
    }

    pub fn world(&self) -> std::sync::MutexGuard<'_, World> {
        self.world.lock().unwrap()
    }

    /// Say it on every open socket.
    pub fn say(&self, what: Value) {
        self.world()
            .sockets
            .values()
            .for_each(|s| drop(s.send(what.clone())));
    }

    /// Someone writes to the bot directly.
    pub fn direct(&self, person: &str, text: &str) {
        self.event(
            json!({"type": "message", "channel_type": "im", "channel": DM,
            "user": person, "text": text, "team": TEAM}),
        );
    }

    pub fn event(&self, event: Value) {
        let n = {
            let mut w = self.world();
            w.events += 1;
            w.events
        };
        self.say(
            json!({"type": "events_api", "envelope_id": format!("env-{n}"),
            "accepts_response_payload": false,
            "payload": {"team_id": TEAM, "api_app_id": "A0INVENTED", "type": "event_callback",
                        "event_id": format!("Ev{n}"), "event": event}}),
        );
    }

    async fn socket(self, stream: tokio::net::TcpStream) {
        let Ok(mut ws) = tokio_tungstenite::accept_async(stream).await else {
            return;
        };
        let (tell, mut told) = unbounded_channel::<Value>();
        let n = {
            let mut w = self.world();
            w.opened += 1;
            let n = w.opened;
            w.sockets.insert(n, tell);
            n
        };
        let hello = json!({"type": "hello", "num_connections": 1,
            "connection_info": {"app_id": "A0INVENTED"}});
        let _ = ws.send(Frame::text(hello.to_string())).await;
        loop {
            tokio::select! {
                Some(what) = told.recv() => {
                    if ws.send(Frame::text(what.to_string())).await.is_err() { break; }
                }
                frame = ws.next() => match frame {
                    Some(Ok(Frame::Text(text))) => {
                        let said: Value = serde_json::from_str(&text).unwrap_or_default();
                        if let Some(id) = said["envelope_id"].as_str() {
                            self.world().acks.push(id.into());
                        }
                    }
                    Some(Ok(Frame::Close(_)) | Err(_)) | None => break,
                    _ => {}
                }
            }
        }
        self.world().sockets.remove(&n);
    }
}

fn error(code: &str) -> Response {
    Json(json!({"ok": false, "error": code})).into_response()
}

async fn method(
    State(fake): State<Fake>,
    Path(method): Path<String>,
    headers: HeaderMap,
    body: String,
) -> Response {
    let args: Value = if headers
        .get("content-type")
        .is_some_and(|t| t.as_bytes().starts_with(b"application/json"))
    {
        serde_json::from_str(&body).unwrap_or_default()
    } else {
        let form: BTreeMap<String, String> = serde_urlencoded::from_str(&body).unwrap_or_default();
        json!(form)
    };
    let arg = |k: &str| args[k].as_str().unwrap_or("").to_string();
    let token = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or("");
    let mut w = fake.world();
    w.calls.push(method.clone());
    let wanted = if method == "apps.connections.open" {
        app_token()
    } else {
        bot_token()
    };
    if token != wanted {
        return error("invalid_auth");
    }
    if w.revoked {
        return error("token_revoked");
    }
    let channel = arg("channel");
    match method.as_str() {
        "auth.test" => {
            let who = json!({"ok": true, "team": "Hearth and Co", "team_id": TEAM,
                "user_id": BOT_USER, "bot_id": "B0BOT", "url": "https://hearth.example/"});
            ([("x-oauth-scopes", SCOPES)], Json(who)).into_response()
        }
        "apps.connections.open" => Json(json!({"ok": true, "url": fake.socket})).into_response(),
        "conversations.info" => {
            let c = if channel == DM {
                json!({"id": DM, "is_im": true, "user": OWNER})
            } else if let Some((name, _)) = w.channels.get(&channel) {
                json!({"id": channel, "name": name, "is_private": true, "is_archived": false})
            } else {
                return error("channel_not_found");
            };
            Json(json!({"ok": true, "channel": c})).into_response()
        }
        "conversations.members" => match w.channels.get(&channel) {
            Some((_, members)) => Json(json!({"ok": true, "members": members})).into_response(),
            None => error("channel_not_found"),
        },
        "conversations.list" => {
            let list: Vec<Value> = w
                .channels
                .iter()
                .map(|(id, (name, _))| json!({"id": id, "name": name, "is_private": true}))
                .collect();
            Json(json!({"ok": true, "channels": list})).into_response()
        }
        "conversations.history" | "conversations.replies" => {
            let root = arg("ts");
            let list: Vec<&Value> = w
                .posts
                .iter()
                .filter(|p| p["channel"] == channel.as_str())
                .filter(|p| {
                    if method == "conversations.history" {
                        p["thread_ts"].is_null() || p["reply_broadcast"] == true
                    } else {
                        p["ts"] == root.as_str() || p["thread_ts"] == root.as_str()
                    }
                })
                .collect();
            Json(json!({"ok": true, "messages": list})).into_response()
        }
        "chat.postMessage" => {
            let fail = w.fails.pop_front();
            match &fail {
                Some(Fail::Rate(seconds)) => {
                    return (
                        StatusCode::TOO_MANY_REQUESTS,
                        [("retry-after", seconds.to_string())],
                    )
                        .into_response()
                }
                Some(Fail::Status(code)) => {
                    return StatusCode::from_u16(*code).unwrap().into_response()
                }
                Some(Fail::Error(code)) => return error(code),
                _ => {}
            }
            if channel != DM && !w.channels.contains_key(&channel) {
                return error("channel_not_found");
            }
            w.clock += 1;
            let ts = format!("1700000000.{:06}", w.clock);
            let mut kept = args.clone();
            kept["ts"] = json!(ts);
            w.posts.push(kept);
            if matches!(fail, Some(Fail::Swallow)) {
                // taken, and the answer never comes
                return StatusCode::BAD_GATEWAY.into_response();
            }
            Json(json!({"ok": true, "ts": ts, "channel": channel})).into_response()
        }
        _ => error("unknown_method"),
    }
}

/// What it holds.
async fn look(State(fake): State<Fake>) -> Json<Value> {
    let w = fake.world();
    Json(
        json!({"posts": w.posts, "calls": w.calls, "acks": w.acks, "opened": w.opened,
               "open": w.sockets.len()}),
    )
}

/// `{direct: {person, text}}`, `{fail: "rate:2" | "status:500" | "swallow" |
/// "error:<code>"}`, `{members: {channel, people}}`, `{revoked}`, `{say}`.
async fn control(State(fake): State<Fake>, Json(what): Json<Value>) -> Json<Value> {
    if what["direct"].is_object() {
        fake.direct(
            what["direct"]["person"].as_str().unwrap_or(OWNER),
            what["direct"]["text"].as_str().unwrap_or(""),
        );
    }
    if what["say"].is_object() {
        fake.say(what["say"].clone());
    }
    let mut w = fake.world();
    if let Some(fail) = what["fail"].as_str() {
        let (kind, value) = fail.split_once(':').unwrap_or((fail, ""));
        w.fails.push_back(match kind {
            "rate" => Fail::Rate(value.parse().unwrap_or(1)),
            "status" => Fail::Status(value.parse().unwrap_or(500)),
            "error" => Fail::Error(value.into()),
            _ => Fail::Swallow,
        });
    }
    if let Some(id) = what["members"]["channel"].as_str() {
        let people = serde_json::from_value(what["members"]["people"].clone()).unwrap_or_default();
        if let Some(c) = w.channels.get_mut(id) {
            c.1 = people;
        }
    }
    if let Some(revoked) = what["revoked"].as_bool() {
        w.revoked = revoked;
    }
    Json(json!({"ok": true}))
}
