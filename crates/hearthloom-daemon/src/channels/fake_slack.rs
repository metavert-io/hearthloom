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
    /// What people wrote, where the bot reads.
    pub heard: Vec<Value>,
    /// Every `chat.update`, as it was asked for.
    pub edits: Vec<Value>,
    pub edit_fails: VecDeque<Fail>,
    /// What `chat.delete` took away.
    pub deleted: Vec<Value>,
    /// How the next calls of a method go wrong, before it does anything
    /// (`Swallow`: after).
    pub fails_at: BTreeMap<String, VecDeque<Fail>>,
    /// The payload of the last event.
    last: Value,
    /// The tokens are refused.
    pub revoked: bool,
    /// The workspace and the bot the tokens belong to.
    pub team: String,
    pub bot: String,
    /// Methods it refuses, each with its error.
    pub refuses: BTreeMap<String, String>,
    /// The most a page holds, whatever limit is asked (0: Slack's own most).
    /// Slack says a page can be shorter than asked with more to come.
    pub page: usize,
    clock: u64,
    events: u64,
}

impl World {
    fn time(&mut self) -> String {
        self.clock += 1;
        format!("{}.{:06}", now(), self.clock)
    }

    /// The sockets open now.
    pub fn open(&self) -> usize {
        self.sockets.len()
    }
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
        let mut world = World {
            team: TEAM.into(),
            bot: BOT_USER.into(),
            ..Default::default()
        };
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

    /// An event goes to ONE of the open sockets.
    fn hand(&self, payload: Value) {
        let mut w = self.world();
        w.events += 1;
        let envelope = json!({"type": "events_api", "envelope_id": format!("env-{}", w.events),
            "accepts_response_payload": false, "payload": payload});
        if let Some(socket) = w.sockets.values().next_back() {
            let _ = socket.send(envelope);
        }
        w.last = payload;
    }

    /// The same event once more, as when it wasn't acknowledged in time.
    pub fn again(&self) {
        let last = self.world().last.clone();
        self.hand(last);
    }

    /// A person writes, in a thread or not. Its ts.
    pub fn writes(&self, person: &str, channel: &str, text: &str, thread: Option<&str>) -> String {
        self.writes_more(person, channel, text, thread, json!({}))
    }

    /// The same, with more in the event than that.
    pub fn writes_more(
        &self,
        person: &str,
        channel: &str,
        text: &str,
        thread: Option<&str>,
        more: Value,
    ) -> String {
        let kind = if channel.starts_with('D') {
            "im"
        } else {
            "group"
        };
        let ts = self.world().time();
        let mut event = json!({"type": "message", "channel_type": kind, "channel": channel,
            "user": person, "text": text, "team": TEAM, "ts": ts, "event_ts": ts});
        if let Some(thread) = thread {
            event["thread_ts"] = json!(thread);
        }
        for (k, v) in more.as_object().into_iter().flatten() {
            event[k] = v.clone();
        }
        let ts = event["ts"].as_str().unwrap_or("").to_string();
        self.world().heard.push(event.clone());
        self.event(event);
        ts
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
        self.writes(person, DM, text, None);
    }

    pub fn event(&self, event: Value) {
        let n = self.world().events + 1;
        self.hand(
            json!({"team_id": TEAM, "api_app_id": "A0INVENTED", "type": "event_callback",
            "event_id": format!("Ev{n}"), "is_ext_shared_channel": false, "event": event}),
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

/// What goes wrong before anything is taken.
fn failed(fail: &Fail) -> Option<Response> {
    Some(match fail {
        Fail::Rate(seconds) => (
            StatusCode::TOO_MANY_REQUESTS,
            [("retry-after", seconds.to_string())],
        )
            .into_response(),
        Fail::Status(code) => StatusCode::from_u16(*code).unwrap().into_response(),
        Fail::Error(code) => error(code),
        Fail::Swallow => return None,
    })
}

/// One page of a list, and where the next begins ("" at the end).
fn paged(key: &str, all: Vec<Value>, args: &Value, most: usize) -> Response {
    // a form's numbers are text
    let number = |k: &str| {
        let text = args[k].as_str().map(String::from);
        text.unwrap_or_else(|| args[k].to_string())
            .parse::<usize>()
            .ok()
    };
    let limit = number("limit").unwrap_or(100).clamp(1, 1000);
    let limit = if most == 0 { limit } else { limit.min(most) };
    let cursor = args["cursor"].as_str().unwrap_or("");
    let Some(from) = (match cursor {
        "" => Some(0),
        c => c.strip_prefix("next:").and_then(|n| n.parse().ok()),
    }) else {
        return error("invalid_cursor");
    };
    let end = (from + limit).min(all.len());
    let next = match end < all.len() {
        true => format!("next:{end}"),
        false => String::new(),
    };
    let page = all.get(from..end).unwrap_or_default();
    Json(json!({"ok": true, key: page, "has_more": !next.is_empty(),
        "response_metadata": {"next_cursor": next}}))
    .into_response()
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
        Json::from_bytes(body.as_bytes()).map_or(Value::Null, |Json(args)| args)
    } else {
        let form = reqwest::Url::parse(&format!("http://form/?{body}")).unwrap();
        let form: BTreeMap<String, String> = form.query_pairs().into_owned().collect();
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
    if let Some(code) = w.refuses.get(&method) {
        return error(code);
    }
    let fail = w.fails_at.get_mut(&method).and_then(VecDeque::pop_front);
    if let Some(answer) = fail.as_ref().and_then(failed) {
        return answer;
    }
    let channel = arg("channel");
    match method.as_str() {
        "auth.test" => {
            let name = if w.team == TEAM {
                "Hearth and Co"
            } else {
                "Harbour and Co"
            };
            let who = json!({"ok": true, "team": name, "team_id": w.team,
                "user_id": w.bot, "bot_id": "B0BOT", "url": "https://hearth.example/"});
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
            Some((_, members)) => {
                let all = members.iter().map(|m| json!(m)).collect();
                paged("members", all, &args, w.page)
            }
            None => error("channel_not_found"),
        },
        "conversations.list" => {
            let list: Vec<Value> = w
                .channels
                .iter()
                .map(|(id, (name, _))| json!({"id": id, "name": name, "is_private": true}))
                .collect();
            paged("channels", list, &args, w.page)
        }
        "conversations.history" | "conversations.replies" => {
            if channel != DM && !w.channels.contains_key(&channel) {
                return error("channel_not_found");
            }
            let root = arg("ts");
            let time = |ts: &str| ts.parse::<f64>().unwrap_or(0.0);
            // only messages after `oldest`; without it, all
            let oldest = time(&arg("oldest"));
            let after = |p: &Value| time(p["ts"].as_str().unwrap_or("")) > oldest;
            let mut all: Vec<&Value> = w.posts.iter().chain(&w.heard).collect();
            all.sort_by(|a, b| {
                time(a["ts"].as_str().unwrap_or(""))
                    .total_cmp(&time(b["ts"].as_str().unwrap_or("")))
            });
            let there = all.into_iter().filter(|p| p["channel"] == channel.as_str());
            let list: Vec<Value> = if method == "conversations.history" {
                // the newest first; a reply only when it was shown there too
                there
                    .rev()
                    .filter(|p| p["thread_ts"].is_null() || p["reply_broadcast"] == true)
                    .filter(|p| after(p))
                    .cloned()
                    .collect()
            } else {
                let thread: Vec<Value> = there
                    .filter(|p| p["ts"] == root.as_str() || p["thread_ts"] == root.as_str())
                    .cloned()
                    .collect();
                if !thread.iter().any(|p| p["ts"] == root.as_str()) {
                    return error("thread_not_found");
                }
                // its first message always, then what is newer
                let first = |p: &Value| p["ts"] == root.as_str();
                let mut thread = thread;
                thread.retain(|p| first(p) || after(p));
                thread
            };
            paged("messages", list, &args, w.page)
        }
        "chat.postMessage" => {
            let fail = w.fails.pop_front();
            if let Some(answer) = fail.as_ref().and_then(failed) {
                return answer;
            }
            if channel != DM && !w.channels.contains_key(&channel) {
                return error("channel_not_found");
            }
            if let Some(code) = improper(&args) {
                return error(code);
            }
            let ts = w.time();
            let mut kept = args.clone();
            kept["ts"] = json!(ts);
            w.posts.push(kept);
            if matches!(fail, Some(Fail::Swallow)) {
                // taken, and the answer never comes
                return StatusCode::BAD_GATEWAY.into_response();
            }
            Json(json!({"ok": true, "ts": ts, "channel": channel})).into_response()
        }
        // only its own messages, and only what is given is changed
        "chat.update" => {
            match w.edit_fails.pop_front() {
                Some(Fail::Error(code)) => return error(&code),
                Some(_) => return StatusCode::BAD_GATEWAY.into_response(),
                None => {}
            }
            if let Some(code) = improper(&args) {
                return error(code);
            }
            let ts = arg("ts");
            w.edits.push(args.clone());
            let its = |p: &&mut Value| p["channel"] == channel.as_str() && p["ts"] == ts.as_str();
            let Some(post) = w.posts.iter_mut().find(its) else {
                let known = w.heard.iter().any(|p| p["ts"] == ts.as_str());
                return error(if known {
                    "cant_update_message"
                } else {
                    "message_not_found"
                });
            };
            for key in ["text", "blocks"] {
                post[key] = args[key].clone();
            }
            Json(json!({"ok": true, "ts": ts, "channel": channel})).into_response()
        }
        // only its own messages
        "chat.delete" => {
            let ts = arg("ts");
            let its = |p: &Value| p["channel"] == channel.as_str() && p["ts"] == ts.as_str();
            let Some(at) = w.posts.iter().position(its) else {
                return error(match w.heard.iter().any(its) {
                    true => "cant_delete_message",
                    false => "message_not_found",
                });
            };
            let gone = w.posts.remove(at);
            w.deleted.push(gone);
            if matches!(fail, Some(Fail::Swallow)) {
                return StatusCode::BAD_GATEWAY.into_response();
            }
            Json(json!({"ok": true, "ts": ts, "channel": channel})).into_response()
        }
        _ => error("unknown_method"),
    }
}

/// What Slack says of a message it can't take.
fn improper(args: &Value) -> Option<&'static str> {
    let size = |v: &Value| v.as_str().unwrap_or("").encode_utf16().count();
    let blocks = args["blocks"].as_array();
    let too_long = |b: &Value| size(&b["text"]["text"]) > 3000;
    if size(&args["text"]) > 4000 {
        return Some("msg_too_long");
    }
    // an id may be left out, never empty
    let no_id = |b: &Value| b["block_id"] == "";
    let bad = |b: &Vec<Value>| b.len() > 50 || b.iter().any(|b| too_long(b) || no_id(b));
    let bad = blocks.is_some_and(bad);
    bad.then_some("invalid_blocks")
}

fn now() -> u64 {
    std::time::UNIX_EPOCH.elapsed().map_or(0, |t| t.as_secs())
}

/// What it holds.
async fn look(State(fake): State<Fake>) -> Json<Value> {
    let w = fake.world();
    Json(
        json!({"posts": w.posts, "calls": w.calls, "acks": w.acks, "opened": w.opened,
               "open": w.open(), "edits": w.edits, "deleted": w.deleted}),
    )
}

/// `{direct: {person, text}}`, `{write: {person, channel, text, thread, more}}`
/// (answers its ts), `{again: true}`, `{fail: "rate:2" | "status:500" | "swallow" |
/// "error:<code>"}`, `{members: {channel, people}}`, `{revoked}`, `{team}`,
/// `{say}`.
async fn control(State(fake): State<Fake>, Json(what): Json<Value>) -> Json<Value> {
    if what["direct"].is_object() {
        fake.direct(
            what["direct"]["person"].as_str().unwrap_or(OWNER),
            what["direct"]["text"].as_str().unwrap_or(""),
        );
    }
    let mut ts = Value::Null;
    if what["write"].is_object() {
        let w = &what["write"];
        let said = |key: &str, or: &'static str| w[key].as_str().unwrap_or(or).to_string();
        ts = json!(fake.writes_more(
            &said("person", OWNER),
            &said("channel", DM),
            &said("text", ""),
            w["thread"].as_str(),
            w["more"].clone(),
        ));
    }
    if what["again"] == true {
        fake.again();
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
        let people = what["members"]["people"].as_array().into_iter().flatten();
        let people = people
            .filter_map(|p| Some(p.as_str()?.to_string()))
            .collect();
        if let Some(c) = w.channels.get_mut(id) {
            c.1 = people;
        }
    }
    if let Some(revoked) = what["revoked"].as_bool() {
        w.revoked = revoked;
    }
    if let Some(team) = what["team"].as_str() {
        w.team = team.into();
    }
    Json(json!({"ok": true, "ts": ts}))
}
