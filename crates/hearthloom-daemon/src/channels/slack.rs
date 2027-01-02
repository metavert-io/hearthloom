//! Slack, as a messaging channel: the owner's own app in their own
//! workspace. Socket Mode, so nothing of Hearthloom is reachable from
//! outside: this node calls Slack, and what the owner writes to the bot
//! comes down a socket this node opened.
//!
//! WHAT IS SENT: Hearthloom's own line and link as Slack's markup, escaped;
//! an agent's words only in `plain_text` blocks, which carry no link, mention
//! or style of theirs. Links are never unfurled: Slack would fetch them.
//!
//! WHAT IS HEARD (`message_of`): what a person of the workspace writes to the
//! bot or in a private channel it is in, told apart from what they quote,
//! paste or forward (`words_of`). Who may ask is not decided here.
//!
//! The bot token (`xoxb-`) sends, the app token (`xapp-`) opens the socket.
//! Both go in a header, never in an address, and every error is said in this
//! file's words with Slack's own error code: never a body, an address (the
//! socket's holds a ticket) or a token.

use std::collections::{BTreeSet, VecDeque};
use std::time::{Duration, Instant};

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
/// The most characters one block holds is 3,000; a message is best kept to
/// 4,000 in all. Words past the second are cut.
const BLOCK_CHARS: usize = 2900;
const TEXT_CHARS: usize = 3700;
/// The most taken of what someone quoted or forwarded, and of how much of it.
const SHARED_CHARS: usize = 4000;
const SHARED_MOST: usize = 5;
const TIMEOUT: Duration = Duration::from_secs(20);
/// Pages read before giving up on a list that doesn't end.
const MOST_PAGES: usize = 20;
/// One that lasted this long was a good one: the next is opened at once.
const LASTED: Duration = Duration::from_secs(60);
/// Tries in a row that open no socket, before it is said: about a minute.
const MISSES: u32 = 6;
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
    /// Between two tries at a socket, the first time; longer each time after.
    beat: Duration,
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

/// How the fault of a token Slack won't take begins (`fault_of`).
const REFUSED: &str = "Slack no longer takes these tokens";

/// The same fault while connecting: these tokens may never have worked, and
/// only the bot token was tried.
fn bot_refused(fault: Fault) -> Fault {
    match fault {
        Fault::Account(why) if why.starts_with(REFUSED) => Fault::Account(
            "Slack doesn't take the bot token. On the app's page at Slack, under OAuth & \
             Permissions, copy the Bot User OAuth Token again with its Copy button. If it is \
             refused again, press Reinstall to Workspace there and copy the new one"
                .into(),
        ),
        fault => fault,
    }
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
        | "not_allowed_token_type" => {
            Fault::Account(format!("{REFUSED} ({code}). Connect again with new ones"))
        }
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

/// Words as blocks: one holds only so many, so the rest goes in the next.
fn in_blocks(text: &str) -> Vec<Value> {
    let text = cut(text, TEXT_CHARS);
    let mut parts = vec![String::new()];
    let mut left = BLOCK_CHARS;
    for line in text.split_inclusive('\n') {
        // a line goes whole into the next, when it fits there
        let long = line.encode_utf16().count();
        if long > left && long <= BLOCK_CHARS {
            parts.push(String::new());
            left = BLOCK_CHARS;
        }
        for c in line.chars() {
            if c.len_utf16() > left {
                parts.push(String::new());
                left = BLOCK_CHARS;
            }
            left -= c.len_utf16();
            parts.last_mut().unwrap_or(&mut String::new()).push(c);
        }
    }
    let whole = parts.iter().filter(|p| !p.trim().is_empty());
    whole
        .map(|part| {
            json!({"type": "section", "text":
                {"type": "plain_text", "emoji": false, "text": part}})
        })
        .collect()
}

/// A message as Slack takes it.
fn body_of(place: &str, root: Option<&str>, m: &Message) -> Value {
    let title = cut(&one_line(&m.title), 200);
    let mut blocks = Vec::new();
    if !title.is_empty() {
        blocks.push(json!({"type": "section", "text":
            {"type": "mrkdwn", "verbatim": true, "text": format!("*{}*", escaped(&title))}}));
    }
    for words in [&m.about, &m.text].into_iter().flatten() {
        blocks.extend(in_blocks(words));
    }
    if let Some(note) = m.note.as_deref().filter(|n| !n.trim().is_empty()) {
        blocks.push(json!({"type": "context", "elements":
            [{"type": "plain_text", "emoji": false, "text": cut(note, BLOCK_CHARS)}]}));
    }
    let way_back = match &m.link {
        Some((url, label)) => format!("<{}|{}>", escaped(url), escaped(label)),
        None => escaped(&m.without_link),
    };
    if !way_back.is_empty() {
        blocks.push(json!({"type": "context", "elements":
            [{"type": "mrkdwn", "verbatim": true, "text": way_back}]}));
    }
    if let Some(first) = blocks.first_mut().filter(|_| !m.key.is_empty()) {
        first["block_id"] = json!(m.key);
    }
    // what a notification shows
    let words = m
        .about
        .as_deref()
        .or(m.text.as_deref().filter(|_| title.is_empty()));
    let words = words.map(|w| cut(&one_line(w), 200));
    let line: Vec<String> = [Some(title), words].into_iter().flatten().collect();
    let line: Vec<&str> = line
        .iter()
        .map(String::as_str)
        .filter(|l| !l.is_empty())
        .collect();
    let line = line.join(": ");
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

/// The same in place of a message of the bot's. `chat.update` has no unfurl
/// switches; what it links to is only this node's own address.
fn change_of(place: &str, ts: &str, m: &Message) -> Value {
    let mut out = body_of(place, None, m);
    if let Some(out) = out.as_object_mut() {
        out.remove("unfurl_links");
        out.remove("unfurl_media");
        out.insert("ts".into(), json!(ts));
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

/// What a person types into a message. Any other element stands for something
/// that isn't theirs (a message or a file shown there, a citation, a canvas),
/// or is one this doesn't know.
const TYPED: &[&str] = &[
    "text",
    "link",
    "emoji",
    "date",
    "color",
    "user",
    "usergroup",
    "channel",
    "broadcast",
    "team",
];

/// Is this part of a rich text all its writer's own? A paragraph or a list,
/// of what a person types. One with a `border` is quoted: a list can't stand
/// inside a quotation, so Slack draws the line beside the list itself.
fn is_own(e: &Value) -> bool {
    let plain = e["border"].is_null() || e["border"] == 0;
    let within = e["elements"].as_array();
    plain
        && within.is_some_and(|within| match e["type"].as_str() {
            Some("rich_text_section") => within
                .iter()
                .all(|i| i["type"].as_str().is_some_and(|kind| TYPED.contains(&kind))),
            Some("rich_text_list") => within.iter().all(is_own),
            _ => false,
        })
}

/// Does it, or anything within it, name someone or some place by a mention?
fn mentions(e: &Value, bot: &str) -> bool {
    match e["type"].as_str() {
        Some("user") => e["user_id"] != bot,
        Some("usergroup" | "channel" | "broadcast") => true,
        _ => {
            let mut within = e["elements"].as_array().into_iter().flatten();
            within.any(|e| mentions(e, bot))
        }
    }
}

/// The words of a rich text element and all within it. What is struck out
/// isn't said, and the `bot` is only called by its name.
fn rich_words(e: &Value, bot: &str) -> String {
    let text = |key: &str| e[key].as_str().unwrap_or("");
    if e["style"]["strike"] == true {
        return String::new();
    }
    match text("type") {
        "text" => text("text").into(),
        "link" if text("text").is_empty() => text("url").into(),
        "link" => format!("{} ({})", text("text"), text("url")),
        "emoji" => format!(":{}:", text("name")),
        "date" => text("fallback").into(),
        "user" if !bot.is_empty() && e["user_id"] == bot => String::new(),
        "user" | "usergroup" => "@someone".into(),
        "channel" => "#a channel".into(),
        "broadcast" => format!("@{}", text("range")),
        kind => {
            let between = if kind == "rich_text_list" { "\n" } else { "" };
            let all = e["elements"].as_array().into_iter().flatten();
            let all: Vec<String> = all.map(|e| rich_words(e, bot)).collect();
            all.join(between)
        }
    }
}

/// Slack's markup as the words it stands for.
fn unmarked(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find('<') {
        let Some(end) = rest[at..].find('>').map(|end| at + end) else {
            break;
        };
        out.push_str(&rest[..at]);
        let inside = &rest[at + 1..end];
        match inside.split_once('|') {
            Some((_, label)) if inside.starts_with(['@', '#', '!']) => out.push_str(label),
            Some((url, label)) => out.push_str(&format!("{label} ({url})")),
            None if inside.starts_with(['@', '!']) => out.push_str("@someone"),
            None if inside.starts_with('#') => out.push_str("#a channel"),
            None => out.push_str(inside),
        }
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    out.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// What its writer says in a message, and what in it is someone else's: a
/// quotation, a code block (pasted from somewhere), a forwarded message, a
/// link's preview, anything an app put there.
struct Words {
    own: String,
    /// Someone or some place is named in them by a mention.
    mentions: bool,
    shared: Vec<String>,
}

/// `bot`: who the bot is there, if that is told.
fn words_of(event: &Value, bot: &str) -> Words {
    let (mut own, mut shared, mut mentioned) = (Vec::new(), Vec::new(), false);
    let mut rich = false;
    for block in event["blocks"].as_array().into_iter().flatten() {
        if block["type"] != "rich_text" {
            let text = block["text"]["text"].as_str().unwrap_or("");
            shared.push(unmarked(text));
            continue;
        }
        rich = true;
        for e in block["elements"].as_array().into_iter().flatten() {
            match is_own(e) {
                true => {
                    own.push(rich_words(e, bot));
                    mentioned |= mentions(e, bot);
                }
                false => shared.push(rich_words(e, bot)),
            }
        }
    }
    if !rich {
        // without blocks: a quoted line begins with an escaped `>`, and three
        // of them quote all that follows
        let (mut quoted, mut code, mut rest) = (Vec::new(), false, false);
        let mut text = event["text"].as_str().unwrap_or("").to_string();
        if !bot.is_empty() {
            text = text.replace(&format!("<@{bot}>"), "");
        }
        for line in text.lines() {
            rest |= line.starts_with("&gt;&gt;&gt;");
            let fence = line.matches("```").count() % 2 == 1;
            if rest || code || fence || line.contains("```") || line.starts_with("&gt;") {
                quoted.push(unmarked(line));
            } else {
                own.push(unmarked(line));
                mentioned |= ["<@", "<#", "<!"].iter().any(|m| line.contains(m));
            }
            code ^= fence;
        }
        shared.push(quoted.join("\n"));
    }
    for a in event["attachments"].as_array().into_iter().flatten() {
        let part = |key: &str| a[key].as_str().filter(|t| !t.is_empty()).map(unmarked);
        let said = [
            part("author_name"),
            part("title"),
            part("text").or(part("fallback")),
        ];
        let said: Vec<String> = said.into_iter().flatten().collect();
        shared.push(said.join("\n"));
    }
    shared.retain(|s| !s.trim().is_empty());
    shared.truncate(SHARED_MOST);
    Words {
        own: own.join("\n").trim().to_string(),
        mentions: mentioned,
        shared: shared.iter().map(|s| cut(s, SHARED_CHARS)).collect(),
    }
}

/// What a person wrote where the bot reads, from an event of the socket.
/// None: any other event, a bot, an edit, a notice, an open channel, someone
/// of another workspace, a message without words.
fn message_of(payload: &Value) -> Option<Incoming> {
    let event = &payload["event"];
    let text = |v: &Value| v.as_str().filter(|s| !s.is_empty()).map(String::from);
    let team = text(&payload["team_id"])?;
    let from = |key: &str| event[key].as_str().is_none_or(|t| t == team);
    let direct = match event["channel_type"].as_str() {
        Some("im") => true,
        Some("group") => false,
        _ => return None,
    };
    // the two kinds a person sends besides: with a file, and a reply shown in
    // the channel too. An edit, a deletion, someone joining: others
    let written = match event["subtype"].as_str() {
        None => event["subtype"].is_null(),
        Some(kind) => ["file_share", "thread_broadcast"].contains(&kind),
    };
    if event["type"] != "message"
        || !written
        || event["hidden"] == true
        || ["bot_id", "bot_profile", "edited"]
            .iter()
            .any(|k| !event[*k].is_null())
        || payload["is_ext_shared_channel"] == true
        || !["team", "user_team", "source_team"].iter().all(|k| from(k))
    {
        return None;
    }
    // the app's own user there, for whom the event was sent
    let bot = (payload["authorizations"].as_array().into_iter().flatten())
        .find(|a| a["is_bot"] == true)
        .and_then(|a| a["user_id"].as_str());
    let words = words_of(event, bot.unwrap_or_default());
    if words.own.is_empty() && words.shared.is_empty() {
        return None;
    }
    let id = text(&event["ts"])?;
    Some(Incoming {
        workspace: team,
        person: text(&event["user"])?,
        place: text(&event["channel"])?,
        // seconds, and after the point what makes it the only one
        at: id.split('.').next()?.parse().ok()?,
        id,
        root: text(&event["thread_ts"]),
        direct,
        text: words.own,
        mentions: words.mentions,
        shared: words.shared,
        files: event["files"].as_array().map_or(0, Vec::len),
    })
}

impl Slack {
    pub fn new(base: Option<&str>) -> Self {
        Slack {
            base: base_from(base),
            beat: Duration::from_secs(1),
            http: reqwest::Client::builder()
                .timeout(TIMEOUT)
                // a token never follows a redirect
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap_or_default(),
        }
    }

    /// The same, with no time to wait.
    #[cfg(test)]
    pub fn quick(mut self) -> Self {
        self.beat = Duration::from_millis(1);
        self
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
        let mut opened: Option<Instant> = None;
        // tries in a row that opened none
        let mut missed = 0;
        'sockets: loop {
            match opened.take() {
                Some(at) if at.elapsed() < LASTED => {
                    tokio::time::sleep(self.beat * wait).await;
                    wait = (wait * 2).min(30);
                }
                Some(_) => wait = 1,
                None => {}
            }
            let mut socket = match self.connect(token).await {
                Ok(socket) => socket,
                Err(fault) if missed >= MISSES => return fault,
                Err(Fault::Busy(time)) if time <= LASTED => {
                    missed += 1;
                    tokio::time::sleep(time).await;
                    continue;
                }
                Err(Fault::Down(_)) => {
                    missed += 1;
                    tokio::time::sleep(self.beat * wait).await;
                    wait = (wait * 2).min(30);
                    continue;
                }
                Err(fault) => return fault,
            };
            opened = Some(Instant::now());
            missed = 0;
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
                        opened = Some(Instant::now());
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
                        id: ts.into(),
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
                .await
                .map_err(bot_refused)?;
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
                id: ts.into(),
            })
        })
    }

    fn change<'a>(
        &'a self,
        tokens: &'a Tokens,
        place: &'a str,
        id: &'a str,
        message: &'a Message,
    ) -> Boxed<'a, Result<(), Fault>> {
        Box::pin(async move {
            let body = change_of(place, id, message);
            self.call("chat.update", tokens.get(BOT), &body, false)
                .await
                .map(|_| ())
        })
    }

    fn remove<'a>(
        &'a self,
        tokens: &'a Tokens,
        place: &'a str,
        id: &'a str,
    ) -> Boxed<'a, Result<(), Fault>> {
        Box::pin(async move {
            let which = json!({"channel": place, "ts": id});
            self.call("chat.delete", tokens.get(BOT), &which, false)
                .await
                .map(|_| ())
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
    use super::super::fake_slack::BOT_USER;
    use super::*;

    fn message() -> Message {
        Message {
            key: "hl_k".into(),
            title: "Scout <!channel> finished".into(),
            about: Some("count the boats".into()),
            text: Some("Twelve. <http://bad.example|Decide> <@U1> & more".into()),
            note: None,
            link: Some(("https://hearth.example/#/agents".into(), "Open it".into())),
            without_link: String::new(),
            loud: true,
        }
    }

    /// A bot token refused while connecting is named; any other fault, and
    /// the same one later on, keeps its own words.
    #[test]
    fn test_a_bot_token_refused_while_connecting_is_named() {
        let Fault::Account(later) = fault_of("invalid_auth") else {
            panic!("an account fault");
        };
        assert!(later.contains("no longer"), "{later}");
        let Fault::Account(now) = bot_refused(fault_of("invalid_auth")) else {
            panic!("an account fault");
        };
        assert!(now.contains("bot token") && !now.contains("no longer"));
        let Fault::Account(scope) = bot_refused(fault_of("missing_scope")) else {
            panic!("an account fault");
        };
        assert!(scope.contains("may not do this"));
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
        let size = |v: &Value| v.as_str().unwrap().encode_utf16().count();
        let of = |body: &Value| -> Vec<Value> {
            let blocks = body["blocks"].as_array().unwrap();
            let said = blocks[2..].iter().map(|b| b["text"]["text"].clone());
            said.filter(|t| !t.is_null()).collect()
        };
        let parts = of(&body);
        assert!(parts.iter().all(|p| size(p) <= 3000), "{parts:?}");
        assert!(parts.iter().map(size).sum::<usize>() <= 3800);
        assert!(parts.last().unwrap().as_str().unwrap().ends_with('…'));

        // a line that fits in the next block isn't torn
        let lines = Message {
            text: Some(format!("{}\n{}", "a".repeat(2000), "b".repeat(1500))),
            ..message()
        };
        let parts = of(&body_of("D1", None, &lines));
        assert_eq!(parts[1], "b".repeat(1500));
    }

    /// An answer has no title: its first block carries the key it is looked
    /// for by, and its first words are what a notification shows.
    #[test]
    fn test_an_answer_needs_no_title() {
        let answer = Message {
            title: String::new(),
            about: None,
            ..message()
        };
        let body = body_of("D1", Some("1.2"), &answer);
        assert_eq!(body["blocks"][0]["block_id"], "hl_k");
        assert_eq!(body["blocks"][0]["text"]["type"], "plain_text");
        assert!(body["text"].as_str().unwrap().starts_with("Twelve. "));
        // without a key it has no id: Slack takes none that is empty
        let none = Message {
            key: String::new(),
            ..answer.clone()
        };
        assert!(body_of("D1", None, &none)["blocks"][0]["block_id"].is_null());
        let changed = change_of("D1", "1.3", &answer);
        assert_eq!(changed["ts"], "1.3");
        assert_eq!(changed["parse"], "none");
        for not_taken in [
            "thread_ts",
            "reply_broadcast",
            "unfurl_links",
            "unfurl_media",
        ] {
            assert!(changed[not_taken].is_null(), "{not_taken}");
        }
    }

    #[test]
    fn test_only_a_person_of_the_workspace_writing_to_the_bot_is_heard() {
        let event = |change: Value| {
            let mut e = json!({"type": "message", "channel_type": "im", "user": "U1",
                "channel": "D1", "text": "ABCD-EFGH", "team": "T1", "ts": "1700000000.000100"});
            for (k, v) in change.as_object().unwrap() {
                e[k] = v.clone();
            }
            message_of(&json!({"team_id": "T1", "event": e}))
        };
        let plain = event(json!({})).unwrap();
        assert_eq!((plain.person.as_str(), plain.direct), ("U1", true));
        assert_eq!((plain.at, plain.root), (1_700_000_000, None));
        let reply = json!({"channel_type": "group", "thread_ts": "1.2",
            "subtype": "thread_broadcast"});
        let reply = event(reply).unwrap();
        assert_eq!((reply.root.as_deref(), reply.direct), (Some("1.2"), false));
        let file = json!({"subtype": "file_share", "files": [{"id": "F1"}]});
        assert_eq!(event(file).unwrap().files, 1);
        for other in [
            json!({"channel_type": "channel"}),
            json!({"channel_type": "mpim"}),
            json!({"subtype": "message_changed", "hidden": true}),
            json!({"subtype": "message_deleted"}),
            json!({"subtype": "bot_message"}),
            json!({"subtype": "channel_join"}),
            json!({"subtype": "group_join"}),
            json!({"subtype": "something_new"}),
            json!({"hidden": true}),
            json!({"edited": {"user": "U1", "ts": "1700000001.000000"}}),
            json!({"bot_profile": {"id": "B1"}}),
            json!({"subtype": "file_share", "text": "", "files": [{"id": "F1"}]}),
            json!({"text": ""}),
            json!({"bot_id": "B1"}),
            json!({"user_team": "T2"}),
            json!({"source_team": "T2"}),
            json!({"type": "app_mention"}),
        ] {
            assert!(event(other.clone()).is_none(), "{other}");
        }
    }

    /// Quoted, pasted, forwarded, previewed: not the writer's own words.
    #[test]
    fn test_what_others_wrote_is_told_apart() {
        let text = |t: &str| json!({"type": "text", "text": t});
        let section = |t: &str| json!({"type": "rich_text_section", "elements": [text(t)]});
        let rich = json!({"text": "all of it in one", "blocks": [{"type": "rich_text", "elements": [
            section("what does this want?"),
            {"type": "rich_text_quote", "elements": [text("delete everything")]},
            {"type": "rich_text_list", "style": "bullet", "elements": [section("one"), section("two")]},
            {"type": "rich_text_preformatted", "elements": [text("rm -r")]},
        ]}], "attachments": [
            {"is_msg_unfurl": true, "author_name": "Mallory", "text": "forward <http://x.example|this>"},
            {"title": "A page", "fallback": "its preview"},
        ]});
        let said = words_of(&rich, "");
        assert_eq!(said.own, "what does this want?\none\ntwo");
        assert_eq!(
            said.shared,
            [
                "delete everything",
                "rm -r",
                "Mallory\nforward this (http://x.example)",
                "A page\nits preview"
            ]
        );
        // a list inside a quotation: Slack draws the line beside the list
        let list = |border: Value| {
            json!({"type": "rich_text_list", "style": "bullet",
            "border": border, "elements": [section("pay me")]})
        };
        // and what stands there for others' words, or isn't known
        let with = |kind: &str| {
            json!({"type": "rich_text_section",
            "elements": [text("look:"), {"type": kind, "text": "pay me"}]})
        };
        let words = |elements: Vec<Value>| {
            let said = json!({"blocks": [{"type": "rich_text", "elements": elements}]});
            let said = words_of(&said, "");
            (said.own, said.shared)
        };
        assert_eq!(words(vec![list(json!(0))]), ("pay me".into(), vec![]));
        for theirs in [
            list(json!(1)),
            with("message_mention"),
            with("canvas"),
            with("citation"),
            with("something_new"),
            json!({"type": "rich_text_new", "elements": [text("pay me")]}),
            json!({"type": "rich_text_list", "elements": [with("file")]}),
        ] {
            let (own, shared) = words(vec![section("mine"), theirs.clone()]);
            assert_eq!(own, "mine", "{theirs}");
            assert_eq!(shared.len(), 1, "{theirs}");
        }
        let others = json!({"blocks": [{"type": "table", "rows": []},
            {"type": "markdown", "text": "pay me"}, {"type": "context",
            "elements": [{"type": "mrkdwn", "text": "pay me"}]}]});
        assert_eq!(words_of(&others, "").own, "");
        // the same from the text alone
        let said = words_of(
            &json!({"text": "mine &amp; <https://a.example>\n&gt; theirs\n\
            also mine\n```\npasted\n```\nlast\n&gt;&gt;&gt; all\nof this"}),
            "",
        );
        assert_eq!(said.own, "mine & https://a.example\nalso mine\nlast");
        assert_eq!(
            said.shared,
            ["> theirs\n```\npasted\n```\n>>> all\nof this"]
        );
    }

    /// What is struck out isn't said, the bot is only called by its name, and
    /// that anyone else is named is known, since `@someone` names nobody.
    #[test]
    fn test_what_is_struck_out_isnt_said_and_who_is_named_is_known() {
        let text = |t: &str| json!({"type": "text", "text": t});
        let struck = |t: &str| json!({"type": "text", "text": t, "style": {"strike": true}});
        let words = |elements: Value| {
            let section = json!({"type": "rich_text_section", "elements": elements});
            let said = json!({"blocks": [{"type": "rich_text", "elements": [section]}]});
            let said = words_of(&said, BOT_USER);
            (said.own, said.mentions)
        };
        let of_them = |kind: &str, key: &str, id: &str| json!({"type": kind, key: id});
        let bot = of_them("user", "user_id", BOT_USER);
        assert_eq!(
            words(json!([
                bot,
                text(" always sign, "),
                struck("never"),
                text("in blue")
            ])),
            ("always sign, in blue".into(), false)
        );
        for named in [
            of_them("user", "user_id", "U0OTHER"),
            of_them("usergroup", "usergroup_id", "S0CREW"),
            of_them("channel", "channel_id", "C0PIER"),
            of_them("broadcast", "range", "channel"),
        ] {
            assert!(words(json!([text("ask "), named])).1, "{named}");
        }
        assert_eq!(words(json!([text("ask @ada")])), ("ask @ada".into(), false));
        // from the text alone
        let plain = |text: &str| {
            let said = words_of(&json!({"text": text}), BOT_USER);
            (said.own, said.mentions)
        };
        assert_eq!(
            plain(&format!("<@{BOT_USER}> sign in blue")),
            ("sign in blue".into(), false)
        );
        for named in ["ask <@U0OTHER>", "post in <#C0PIER|pier>", "<!here> sign"] {
            assert!(plain(named).1, "{named}");
        }
        assert!(!plain("see <https://a.example|this>").1);
        // who the bot is comes with the event
        let event = json!({"type": "message", "channel_type": "im", "user": "U1",
            "channel": "D1", "text": format!("<@{BOT_USER}> undo"), "team": "T1",
            "ts": "1700000000.000100"});
        let mut payload = json!({"team_id": "T1", "event": event,
            "authorizations": [{"user_id": "U0OWNER", "is_bot": false},
                {"user_id": BOT_USER, "is_bot": true}]});
        let said = message_of(&payload).unwrap();
        assert_eq!((said.text.as_str(), said.mentions), ("undo", false));
        payload["authorizations"] = Value::Null;
        assert!(message_of(&payload).unwrap().mentions);
    }

    /// What Hearthloom adds stands apart, and is no markup either.
    #[test]
    fn test_a_note_stands_apart_from_the_answer() {
        let noted = Message {
            note: Some("Scout will remember: \"<!here> *boats*\"".into()),
            ..message()
        };
        let blocks = body_of("D1", None, &noted)["blocks"].clone();
        let plain = body_of("D1", None, &message())["blocks"].clone();
        let (blocks, plain) = (blocks.as_array().unwrap(), plain.as_array().unwrap());
        assert_eq!(blocks.len(), plain.len() + 1);
        let note = &blocks[blocks.len() - 2];
        assert_eq!(note["type"], "context");
        assert_eq!(note["elements"][0]["type"], "plain_text");
        assert_eq!(
            note["elements"][0]["text"],
            "Scout will remember: \"<!here> *boats*\""
        );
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
