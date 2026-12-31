//! Slack, as a messaging channel: the owner's own app in their own
//! workspace. Socket Mode, so nothing of Hearthloom is reachable from
//! outside: this node calls Slack, and what the owner writes to the bot
//! comes down a socket this node opened.
//!
//! WHAT IS SENT: Hearthloom's own line and link as Slack's markup, escaped;
//! an agent's words only in `plain_text` blocks, which carry no link, mention
//! or style of theirs. Links are never unfurled: Slack would fetch them.
//!
//! The bot token (`xoxb-`) sends, the app token (`xapp-`) opens the socket.
//! Both go in a header, never in an address, and every error is said in this
//! file's words with Slack's own error code: never a body, an address (the
//! socket's holds a ticket) or a token.

use std::collections::{BTreeSet, VecDeque};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use hearthloom_core::one_line;
use serde_json::{json, Value};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message as Frame;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

use super::{
    Account, Adapter, Audience, Boxed, Fault, Incoming, Message, Place, Receipt, TokenField, Tokens,
};

const API: &str = "https://slack.com/api";
const BOT: &str = "bot_token";
const APP: &str = "app_token";
/// The most characters one block holds is 3,000.
const BLOCK_CHARS: usize = 2900;
const TIMEOUT: Duration = Duration::from_secs(20);
/// Pages read before giving up on a list that doesn't end.
const MOST_PAGES: usize = 20;
/// A socket that says nothing at all this long is dead: Slack pings.
const SILENCE: Duration = Duration::from_secs(120);

/// What the app may do. `im:*` and `chat:write`: the owner's messages with
/// the bot. `groups:*`: private channels it is added to.
const SCOPES: &[&str] = &[
    "chat:write",
    "im:history",
    "im:read",
    "groups:history",
    "groups:read",
];

const TOKENS: &[TokenField] = &[
    TokenField {
        id: BOT,
        label: "Bot token",
        starts: "xoxb-",
        whence: "Install App → Bot User OAuth Token",
    },
    TokenField {
        id: APP,
        label: "App token",
        starts: "xapp-",
        whence: "Basic Information → App-Level Tokens, with the scope connections:write",
    },
];

pub struct Slack {
    base: String,
    http: reqwest::Client,
}

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// Another address for Slack, for tests and trials: this machine's only, so
/// that no setting can send the tokens elsewhere.
fn base_from(set: Option<&str>) -> String {
    set.and_then(|raw| reqwest::Url::parse(raw.trim()).ok())
        .filter(|url| url.scheme() == "http" && url.host_str() == Some("127.0.0.1"))
        .map(|url| url.as_str().trim_end_matches('/').to_string())
        .unwrap_or_else(|| API.into())
}

/// Slack's word for what went wrong, when it reads as one.
fn code_of(body: &Value) -> String {
    body["error"]
        .as_str()
        .filter(|c| {
            (1..=60).contains(&c.len()) && c.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
        })
        .unwrap_or("no reason given")
        .to_string()
}

/// What an error means for whoever sends.
fn fault_of(code: &str) -> Fault {
    match code {
        "ratelimited" | "rate_limited" | "message_limit_exceeded" => {
            Fault::Busy(Duration::from_secs(60))
        }
        "invalid_auth"
        | "not_authed"
        | "token_revoked"
        | "token_expired"
        | "account_inactive"
        | "not_allowed_token_type" => Fault::Account(format!(
            "Slack no longer takes these tokens ({code}). Connect again with new ones"
        )),
        "missing_scope"
        | "no_permission"
        | "access_denied"
        | "ekm_access_denied"
        | "team_access_not_granted" => Fault::Account(format!(
            "the Slack app may not do this ({code}). Make it again from the link, which asks for \
             all it needs"
        )),
        "channel_not_found"
        | "not_in_channel"
        | "is_archived"
        | "user_not_found"
        | "user_disabled"
        | "cannot_dm_bot"
        | "restricted_action"
        | "restricted_action_read_only_channel"
        | "messages_tab_disabled" => {
            Fault::Place(format!("Slack can't deliver to the place chosen ({code})"))
        }
        "thread_not_found" | "message_not_found" | "cannot_reply_to_message" => Fault::Thread,
        // Slack says some of it may have been done
        "fatal_error" | "internal_error" | "request_timeout" | "service_unavailable" => {
            Fault::Unknown(format!("Slack had a fault of its own ({code})"))
        }
        _ => Fault::Message(format!("Slack refused it ({code})")),
    }
}

/// Where the next page begins. Empty: there is none (Slack's own test; the
/// size of a page says nothing).
fn next_of(body: &Value) -> String {
    let next = &body["response_metadata"]["next_cursor"];
    next.as_str().unwrap_or("").to_string()
}

/// `&`, `<` and `>` are what Slack's markup is made of.
fn escaped(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn cut(text: &str, most: usize) -> String {
    // Slack counts as JavaScript does
    let mut left = most;
    let mut out = String::new();
    for c in text.trim().chars() {
        if c.len_utf16() > left {
            return format!("{}…", out.trim_end());
        }
        left -= c.len_utf16();
        out.push(c);
    }
    out
}

/// A message as Slack takes it.
fn body_of(place: &str, root: Option<&str>, m: &Message) -> Value {
    let plain = |text: &str| {
        json!({"type": "section", "text":
        {"type": "plain_text", "emoji": false, "text": cut(text, BLOCK_CHARS)}})
    };
    let title = cut(&one_line(&m.title), 200);
    let mut blocks = vec![json!({"type": "section", "block_id": m.key,
        "text": {"type": "mrkdwn", "verbatim": true, "text": format!("*{}*", escaped(&title))}})];
    blocks.extend(m.about.as_deref().map(plain));
    blocks.extend(m.text.as_deref().map(plain));
    let way_back = match &m.link {
        Some((url, label)) => format!("<{}|{}>", escaped(url), escaped(label)),
        None => escaped(&m.without_link),
    };
    if !way_back.is_empty() {
        blocks.push(json!({"type": "context", "elements":
            [{"type": "mrkdwn", "verbatim": true, "text": way_back}]}));
    }
    // what a notification shows
    let mut line = title;
    if let Some(about) = &m.about {
        line.push_str(&format!(": {}", cut(&one_line(about), 200)));
    }
    let mut out = json!({
        "channel": place, "text": escaped(&line), "blocks": blocks,
        "unfurl_links": false, "unfurl_media": false, "link_names": false, "parse": "none",
        "metadata": {"event_type": "hearthloom_message", "event_payload": {"key": m.key}},
    });
    if let Some(root) = root {
        out["thread_ts"] = json!(root);
        out["reply_broadcast"] = json!(m.loud);
    }
    out
}

/// The link that makes the app, with everything it needs already filled in.
pub fn create_link() -> String {
    let manifest = json!({
        "display_information": {
            "name": "Hearthloom",
            "description": "What your own agents tell you, from your own Hearthloom.",
        },
        "features": {
            "app_home": {"home_tab_enabled": false, "messages_tab_enabled": true,
                "messages_tab_read_only_enabled": false},
            "bot_user": {"display_name": "Hearthloom", "always_online": false},
        },
        "oauth_config": {"scopes": {"bot": SCOPES}},
        "settings": {
            "event_subscriptions": {"bot_events": ["message.im", "message.groups"]},
            "interactivity": {"is_enabled": false},
            "org_deploy_enabled": false,
            "socket_mode_enabled": true,
            "token_rotation_enabled": false,
        },
    });
    let query = serde_urlencoded::to_string([
        ("new_app", "1".to_string()),
        ("manifest_json", manifest.to_string()),
    ])
    .unwrap_or_default();
    format!("https://api.slack.com/apps?{query}")
}

/// What the owner wrote to the bot, from an event of the socket. None: any
/// other event, a bot, an edit, a channel, someone of another workspace.
fn message_of(payload: &Value) -> Option<Incoming> {
    let event = &payload["event"];
    let text = |v: &Value| v.as_str().filter(|s| !s.is_empty()).map(String::from);
    let team = text(&payload["team_id"])?;
    let from = |key: &str| event[key].as_str().is_none_or(|t| t == team);
    if event["type"] != "message"
        || event["channel_type"] != "im"
        || !event["subtype"].is_null()
        || !event["bot_id"].is_null()
        || !["team", "user_team", "source_team"].iter().all(|k| from(k))
    {
        return None;
    }
    Some(Incoming {
        workspace: team,
        person: text(&event["user"])?,
        place: text(&event["channel"])?,
        text: text(&event["text"])?,
    })
}

impl Slack {
    pub fn new(base: Option<&str>) -> Self {
        Slack {
            base: base_from(base),
            http: reqwest::Client::builder()
                .timeout(TIMEOUT)
                // a token never follows a redirect
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap_or_default(),
        }
    }

    /// One call. `read`: it changes nothing, so a lost answer is only a
    /// failure to be tried again.
    async fn call(
        &self,
        method: &str,
        token: &str,
        args: &Value,
        read: bool,
    ) -> Result<(Value, String), Fault> {
        let lost = |why: &str| {
            if read {
                Fault::Down(why.into())
            } else {
                Fault::Unknown(why.into())
            }
        };
        let request = self
            .http
            .post(format!("{}/{method}", self.base))
            .bearer_auth(token);
        let request = if read {
            // the reading methods take a form, not JSON
            let form: Vec<(&str, String)> = args
                .as_object()
                .into_iter()
                .flatten()
                .map(|(k, v)| (k.as_str(), v.as_str().map_or(v.to_string(), String::from)))
                .collect();
            request.form(&form)
        } else {
            request.json(args)
        };
        let answer = request.send().await.map_err(|e| {
            if e.is_connect() {
                Fault::Down("Slack can't be reached from this node".into())
            } else {
                lost("Slack didn't answer")
            }
        })?;
        let status = answer.status();
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
            let seconds = answer
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.trim().parse::<u64>().ok())
                .unwrap_or(30);
            return Err(Fault::Busy(Duration::from_secs(seconds.clamp(1, 3600))));
        }
        if !status.is_success() {
            return Err(lost(&format!("Slack answered {}", status.as_u16())));
        }
        let scopes = answer
            .headers()
            .get("x-oauth-scopes")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        let body: Value = answer
            .json()
            .await
            .map_err(|_| lost("Slack's answer couldn't be read"))?;
        if body["ok"] == true {
            return Ok((body, scopes));
        }
        let fault = fault_of(&code_of(&body));
        Err(match fault {
            Fault::Unknown(why) if read => Fault::Down(why),
            fault => fault,
        })
    }

    async fn read(&self, method: &str, token: &str, args: Value) -> Result<Value, Fault> {
        self.call(method, token, &args, true).await.map(|(b, _)| b)
    }

    /// The address of a new socket: Slack's own, or this machine's when
    /// Slack stands in there.
    async fn socket_address(&self, token: &str) -> Result<String, Fault> {
        let body = self.read("apps.connections.open", token, json!({})).await?;
        let raw = body["url"].as_str().unwrap_or("");
        let good = reqwest::Url::parse(raw).is_ok_and(|url| {
            let host = url.host_str().unwrap_or("");
            if self.base == API {
                url.scheme() == "wss" && (host == "slack.com" || host.ends_with(".slack.com"))
            } else {
                url.scheme() == "ws" && host == "127.0.0.1"
            }
        });
        if !good {
            return Err(Fault::Down("Slack gave no address to listen on".into()));
        }
        Ok(raw.into())
    }

    /// A socket that has said hello.
    async fn connect(&self, token: &str) -> Result<Socket, Fault> {
        let address = self.socket_address(token).await?;
        // an error of the socket's can quote the address and its ticket
        let failed = || Fault::Down("the connection to Slack couldn't be opened".into());
        let (mut socket, _) =
            tokio::time::timeout(TIMEOUT, tokio_tungstenite::connect_async(address))
                .await
                .map_err(|_| failed())?
                .map_err(|_| failed())?;
        tokio::time::timeout(TIMEOUT, async {
            while let Some(Ok(frame)) = socket.next().await {
                let said: Value = match &frame {
                    Frame::Text(text) => serde_json::from_str(text).unwrap_or_default(),
                    _ => continue,
                };
                if said["type"] == "hello" {
                    return true;
                }
            }
            false
        })
        .await
        .ok()
        .filter(|hello| *hello)
        .map(|_| socket)
        .ok_or_else(failed)
    }

    /// Listen until the caller lets go. Every envelope is acknowledged at
    /// once; one that comes twice is handed over once. Slack closes a socket
    /// every few hours: told so, it opens the next before it leaves this one.
    async fn stay(&self, token: &str, heard: mpsc::Sender<Incoming>) -> Fault {
        let mut seen: (BTreeSet<String>, VecDeque<String>) = Default::default();
        let mut wait = 1;
        'sockets: loop {
            let mut socket = match self.connect(token).await {
                Ok(socket) => socket,
                Err(Fault::Busy(time)) => {
                    tokio::time::sleep(time).await;
                    continue;
                }
                Err(Fault::Down(_)) => {
                    tokio::time::sleep(Duration::from_secs(wait)).await;
                    wait = (wait * 2).min(30);
                    continue;
                }
                Err(fault) => return fault,
            };
            wait = 1;
            loop {
                let Ok(Some(Ok(frame))) = tokio::time::timeout(SILENCE, socket.next()).await else {
                    continue 'sockets;
                };
                let said: Value = match &frame {
                    Frame::Text(text) => serde_json::from_str(text).unwrap_or_default(),
                    Frame::Close(_) => continue 'sockets,
                    // the library answers a ping itself, on the next write
                    Frame::Ping(_) => {
                        let _ = socket.flush().await;
                        continue;
                    }
                    _ => continue,
                };
                if said["type"] == "disconnect" {
                    if said["reason"] == "link_disabled" {
                        return Fault::Account(
                            "Socket Mode is switched off in the Slack app's settings".into(),
                        );
                    }
                    if let Ok(next) = self.connect(token).await {
                        let mut old = std::mem::replace(&mut socket, next);
                        let _ = old.close(None).await;
                        continue;
                    }
                    continue 'sockets;
                }
                let Some(envelope) = said["envelope_id"].as_str() else {
                    continue;
                };
                let ack = json!({"envelope_id": envelope}).to_string();
                if socket.send(Frame::text(ack)).await.is_err() {
                    // not acknowledged: Slack sends it again
                    continue 'sockets;
                }
                let payload = &said["payload"];
                let id = payload["event_id"].as_str().unwrap_or(envelope).to_string();
                if !seen.0.insert(id.clone()) {
                    continue;
                }
                seen.1.push_back(id);
                if seen.1.len() > 500 {
                    if let Some(old) = seen.1.pop_front() {
                        seen.0.remove(&old);
                    }
                }
                if said["type"] == "events_api" {
                    if let Some(message) = message_of(payload) {
                        if heard.send(message).await.is_err() {
                            let _ = socket.close(None).await;
                            return Fault::Down("nobody listens any more".into());
                        }
                    }
                }
            }
        }
    }

    async fn audience_of(&self, token: &str, place: &str) -> Result<Audience, Fault> {
        let body = self
            .read("conversations.info", token, json!({"channel": place}))
            .await?;
        let c = &body["channel"];
        if c["is_im"] == true {
            return Ok(Audience {
                name: "direct messages".into(),
                private: true,
                people: c["user"].as_str().map(String::from).into_iter().collect(),
            });
        }
        let shared = [
            "is_shared",
            "is_ext_shared",
            "is_org_shared",
            "is_pending_ext_shared",
            "is_mpim",
        ]
        .iter()
        .any(|k| c[*k] == true);
        let name = format!("#{}", one_line(c["name"].as_str().unwrap_or("a channel")));
        let private = c["is_private"] == true && !shared && c["is_archived"] != true;
        if !private {
            return Ok(Audience {
                name,
                private,
                people: Vec::new(),
            });
        }
        // to the end: a page can be short, or empty, with more to come
        let mut people = Vec::new();
        let mut cursor = String::new();
        for _ in 0..MOST_PAGES {
            let args = json!({"channel": place, "limit": 200, "cursor": cursor});
            let body = self.read("conversations.members", token, args).await?;
            let page = body["members"].as_array().into_iter().flatten();
            people.extend(page.filter_map(|m| m.as_str().map(String::from)));
            cursor = next_of(&body);
            if cursor.is_empty() {
                return Ok(Audience {
                    name,
                    private,
                    people,
                });
            }
        }
        Err(Fault::Place(format!(
            "Slack didn't say to the end who is in {name}"
        )))
    }

    async fn places_of(&self, token: &str) -> Result<Vec<Place>, Fault> {
        let mut out = Vec::new();
        let mut cursor = String::new();
        for _ in 0..10 {
            let body = self
                .read(
                    "conversations.list",
                    token,
                    json!({"types": "private_channel", "exclude_archived": true, "limit": 200,
                           "cursor": cursor}),
                )
                .await?;
            for c in body["channels"].as_array().into_iter().flatten() {
                if let (Some(id), Some(name)) = (c["id"].as_str(), c["name"].as_str()) {
                    out.push(Place {
                        id: id.into(),
                        name: format!("#{}", one_line(name)),
                    });
                }
            }
            cursor = next_of(&body);
            if cursor.is_empty() {
                break;
            }
        }
        Ok(out)
    }

    /// Is the message with this key there already? Its own thread, or the
    /// place, is looked through from `since` on, to the end: what wasn't
    /// looked at isn't said to be missing.
    async fn look_for(
        &self,
        token: &str,
        place: &str,
        root: Option<&str>,
        key: &str,
        since: i64,
    ) -> Result<Option<Receipt>, Fault> {
        let mut cursor = String::new();
        for _ in 0..MOST_PAGES {
            let mut args = json!({"channel": place, "oldest": since.to_string(), "limit": 200,
                "include_all_metadata": true, "cursor": cursor});
            let method = match root {
                Some(root) => {
                    args["ts"] = json!(root);
                    "conversations.replies"
                }
                None => "conversations.history",
            };
            let body = self.read(method, token, args).await?;
            for m in body["messages"].as_array().into_iter().flatten() {
                let ours = m["metadata"]["event_payload"]["key"] == key
                    || m["blocks"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .any(|b| b["block_id"] == key);
                if let Some(ts) = m["ts"].as_str().filter(|_| ours) {
                    return Ok(Some(Receipt {
                        root: root.unwrap_or(ts).into(),
                    }));
                }
            }
            cursor = next_of(&body);
            if cursor.is_empty() {
                return Ok(None);
            }
        }
        Err(Fault::Message(
            "there is too much in Slack to look for it".into(),
        ))
    }
}

impl Adapter for Slack {
    fn id(&self) -> &'static str {
        "slack"
    }

    fn name(&self) -> &'static str {
        "Slack"
    }

    fn tokens(&self) -> &'static [TokenField] {
        TOKENS
    }

    fn setup(&self) -> Value {
        json!({
            "link": create_link(),
            "link_label": "Create the Slack app",
            "steps": [
                "Pick your own workspace and press Create. Everything is filled in.",
                "Press Install to Workspace, then Allow. Copy the Bot User OAuth Token (xoxb-…).",
                "Under Basic Information → App-Level Tokens, make one with connections:write. \
                 Copy it (xapp-…).",
            ],
            "warning": "Leave token rotation off: it can't be turned off again, and Hearthloom \
                        doesn't use it.",
            "pair": "In Slack, open Hearthloom under Apps and send it this code as a message.",
            "place": "To use a private channel, make one in Slack with only you in it, and add \
                      Hearthloom to it.",
        })
    }

    fn check<'a>(&'a self, tokens: &'a Tokens) -> Boxed<'a, Result<Account, Fault>> {
        Box::pin(async move {
            let (who, scopes) = self
                .call("auth.test", tokens.get(BOT), &json!({}), true)
                .await?;
            // Slack names what the token may do with every answer
            let lacks: Vec<&str> = SCOPES
                .iter()
                .copied()
                .filter(|s| !scopes.is_empty() && !scopes.split(',').any(|h| h.trim() == *s))
                .collect();
            if !lacks.is_empty() {
                return Err(Fault::Account(format!(
                    "the bot token lacks {}. Make the app again from the link, or install it again",
                    lacks.join(", ")
                )));
            }
            let text = |key: &str| who[key].as_str().unwrap_or("").to_string();
            let account = Account {
                workspace: text("team_id"),
                workspace_name: one_line(&text("team")),
                bot: text("user_id"),
            };
            if account.workspace.is_empty() || account.bot.is_empty() || who["bot_id"].is_null() {
                return Err(Fault::Account(
                    "that isn't a bot's token: copy the Bot User OAuth Token".into(),
                ));
            }
            self.socket_address(tokens.get(APP))
                .await
                .map_err(|fault| match fault {
                    Fault::Account(_) => Fault::Account(
                        "Slack doesn't take the app token: it needs the scope connections:write"
                            .into(),
                    ),
                    fault => fault,
                })?;
            Ok(account)
        })
    }

    fn listen<'a>(&'a self, tokens: &'a Tokens, heard: mpsc::Sender<Incoming>) -> Boxed<'a, Fault> {
        Box::pin(self.stay(tokens.get(APP), heard))
    }

    fn audience<'a>(
        &'a self,
        tokens: &'a Tokens,
        place: &'a str,
    ) -> Boxed<'a, Result<Audience, Fault>> {
        Box::pin(self.audience_of(tokens.get(BOT), place))
    }

    fn places<'a>(&'a self, tokens: &'a Tokens) -> Boxed<'a, Result<Vec<Place>, Fault>> {
        Box::pin(self.places_of(tokens.get(BOT)))
    }

    fn send<'a>(
        &'a self,
        tokens: &'a Tokens,
        place: &'a str,
        root: Option<&'a str>,
        message: &'a Message,
    ) -> Boxed<'a, Result<Receipt, Fault>> {
        Box::pin(async move {
            let body = body_of(place, root, message);
            let (said, _) = self
                .call("chat.postMessage", tokens.get(BOT), &body, false)
                .await?;
            let ts = said["ts"].as_str().unwrap_or("");
            if ts.is_empty() {
                return Err(Fault::Unknown("Slack didn't say where it put it".into()));
            }
            Ok(Receipt {
                root: root.unwrap_or(ts).into(),
            })
        })
    }

    fn find<'a>(
        &'a self,
        tokens: &'a Tokens,
        place: &'a str,
        root: Option<&'a str>,
        key: &'a str,
        since: i64,
    ) -> Boxed<'a, Result<Option<Receipt>, Fault>> {
        Box::pin(self.look_for(tokens.get(BOT), place, root, key, since))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message() -> Message {
        Message {
            key: "hl_k".into(),
            title: "Scout <!channel> finished".into(),
            about: Some("count the boats".into()),
            text: Some("Twelve. <http://bad.example|Decide> <@U1> & more".into()),
            link: Some(("https://hearth.example/#/agents".into(), "Open it".into())),
            without_link: String::new(),
            loud: true,
        }
    }

    #[test]
    fn test_an_agents_words_make_no_link_mention_or_style() {
        let body = body_of("D1", None, &message());
        let blocks = body["blocks"].as_array().unwrap();
        assert_eq!(
            blocks[0]["text"]["text"],
            "*Scout &lt;!channel&gt; finished*"
        );
        for b in &blocks[1..3] {
            assert_eq!(b["text"]["type"], "plain_text");
        }
        assert_eq!(
            blocks[3]["elements"][0]["text"],
            "<https://hearth.example/#/agents|Open it>"
        );
        assert_eq!(body["unfurl_links"], false);
        assert_eq!(body["unfurl_media"], false);
        assert!(!body["text"].as_str().unwrap().contains('<'));
        assert!(body["thread_ts"].is_null());
        assert_eq!(body_of("D1", Some("1.2"), &message())["thread_ts"], "1.2");
    }

    #[test]
    fn test_long_words_are_cut_to_what_a_block_holds() {
        let long = Message {
            text: Some("🔥".repeat(3000)),
            ..message()
        };
        let body = body_of("D1", None, &long);
        let text = body["blocks"][2]["text"]["text"].as_str().unwrap();
        assert!(text.encode_utf16().count() <= 3000 && text.ends_with('…'));
    }

    #[test]
    fn test_only_a_person_of_the_workspace_writing_to_the_bot_is_heard() {
        let event = |change: Value| {
            let mut e = json!({"type": "message", "channel_type": "im", "user": "U1",
                "channel": "D1", "text": "ABCD-EFGH", "team": "T1"});
            for (k, v) in change.as_object().unwrap() {
                e[k] = v.clone();
            }
            message_of(&json!({"team_id": "T1", "event": e}))
        };
        assert_eq!(event(json!({})).unwrap().person, "U1");
        for other in [
            json!({"channel_type": "group"}),
            json!({"subtype": "message_changed"}),
            json!({"bot_id": "B1"}),
            json!({"user_team": "T2"}),
            json!({"source_team": "T2"}),
            json!({"type": "app_mention"}),
        ] {
            assert!(event(other.clone()).is_none(), "{other}");
        }
    }

    #[test]
    fn test_the_tokens_go_to_slack_or_to_this_machine_only() {
        for refused in [
            "https://slack.example.com/api",
            "http://localhost:1/api",
            "http://127.0.0.1.example.com/api",
            "http://10.0.0.1/api",
            "nonsense",
        ] {
            assert_eq!(base_from(Some(refused)), API, "{refused}");
        }
        assert_eq!(
            base_from(Some("http://127.0.0.1:9/api/")),
            "http://127.0.0.1:9/api"
        );
    }

    #[test]
    fn test_the_link_makes_the_smallest_app_that_does_it() {
        let link = create_link();
        let query = link.strip_prefix("https://api.slack.com/apps?").unwrap();
        let args: Vec<(String, String)> = serde_urlencoded::from_str(query).unwrap();
        assert_eq!(args[0], ("new_app".into(), "1".into()));
        let m: Value = serde_json::from_str(&args[1].1).unwrap();
        assert_eq!(m["settings"]["token_rotation_enabled"], false);
        assert_eq!(m["settings"]["socket_mode_enabled"], true);
        let scopes = m["oauth_config"]["scopes"]["bot"].as_array().unwrap();
        assert!(scopes
            .iter()
            .all(|s| !s.as_str().unwrap().contains("channels:")
                && s != "chat:write.customize"
                && s != "groups:write"));
    }

    #[test]
    fn test_an_error_says_its_code_and_nothing_else() {
        let body = json!({"error": format!("bad {}-secret", "xoxb")});
        assert_eq!(code_of(&body), "no reason given");
        assert_eq!(code_of(&json!({"error": "is_archived"})), "is_archived");
    }
}
