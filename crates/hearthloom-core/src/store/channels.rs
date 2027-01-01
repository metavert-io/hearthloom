//! MESSAGING CHANNELS (v89): where the lines of the agents' message log
//! (`agent_log.rs`) are sent besides being kept here, and what became of
//! each (`channel_outbox`). Nothing here names a provider or talks to one:
//! that is the daemon's `channels/`.
//!
//! ONE NODE, THE HOST, sends for a channel, changes it and writes its
//! outbox. The other nodes hold a copy (leg `/v1/sync/channels`), to show
//! it. Connecting the channel on another node claims it there; between two
//! claims the later wins, whatever was changed since on the node that had it.
//! The provider's tokens are in no table: they are sealed on the host.
//!
//! WHAT IS SENT IS DECIDED FROM THE LOG AS IT GOES. The outbox holds no
//! words, only which line it stands for. A line gets a row once (its key is
//! the channel and the line), so none is sent twice for being looked at
//! again. `since` is where a channel begins: when it was paired, resumed or
//! given other senders. Nothing from before it is ever sent.
//!
//! A row goes waiting → sending → sent, or ends `failed` (it couldn't be
//! sent) or `kept` (it isn't to be). It is `sending` from before the request
//! until its answer is known, so what a restart finds `sending` may have
//! arrived: the daemon looks before it sends again. An ended row stays
//! ended, across sync too.
//!
//! WHAT THE OWNER ASKS THERE (v90, `channel_asks`): which message was taken
//! as a question, in which thread, and the conversation of Ask's it went on
//! in. No words: those are in `ask_log`, like any question's. A message is
//! taken once, whoever brings it again. Kept on the host alone, a few days.
//!
//! AN AGENT'S OWN PLACE (v91, `agent_at`): what the owner writes there is for
//! that agent. Whose it was is kept with the message (`channel_asks.agent`)
//! and compared again at every step, and so is what the message did to what
//! the agent was told (`told`, `AskTold`): that change is made in the same
//! store operation that looks whether the channel still stands.

use std::collections::BTreeMap;

use anyhow::{anyhow, bail, Result};
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::charters::takes_stamp;
use super::clearance::agent_id_shaped;
use super::guidance::{self, Guidance, NewGuidance, Told};
use super::{
    journal_row, record_mutation, Actor, AgentTaskRow, Clearance, NewAgentTask, Sees, Store,
};
use crate::one_line;
use crate::time::now_utc;

/// How long a line may wait to be sent. After it, it is given up.
pub const CHANNEL_WAIT_HOURS: i64 = 24;
/// Why a line of an agent taken off the senders isn't sent.
pub const NOT_ITS: &str = "its agent's messages aren't sent here";
const NAME_CHARS: usize = 80;
const WHY_CHARS: usize = 300;

/// The states of an outbox row that nothing changes any more.
const ENDED: &[&str] = &["sent", "failed", "kept"];

/// Where in the provider a message goes.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChannelPlace {
    pub id: String,
    pub name: String,
}

/// Which agents' lines are sent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChannelSenders {
    /// Every agent's, those made later too.
    All,
    Only(Vec<String>),
}

impl ChannelSenders {
    pub fn include(&self, agent: &str) -> bool {
        match self {
            ChannelSenders::All => true,
            ChannelSenders::Only(agents) => agents.iter().any(|a| a == agent),
        }
    }
}

/// Hours in which nothing is sent: what comes waits until they end.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuietHours {
    /// `HH:MM`, in `tz`.
    pub from: String,
    pub to: String,
    /// An IANA name.
    pub tz: String,
}

/// Why nothing is being sent, when it should be.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChannelProblem {
    pub why: String,
    pub at: String,
    /// The one place it is about. None: the whole channel.
    #[serde(default)]
    pub place: Option<String>,
    /// The tokens are refused: only new ones end it.
    #[serde(default)]
    pub tokens: bool,
}

impl ChannelProblem {
    /// Does it keep what goes to this place?
    pub fn holds(&self, place: &str) -> bool {
        self.place.as_deref().is_none_or(|p| p == place)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MessagingChannel {
    pub id: String,
    pub provider: String,
    /// The account it is connected to, and who it speaks as there: the
    /// provider's own ids, and the account's name to show.
    pub workspace: String,
    pub workspace_name: String,
    pub bot: String,
    /// The node that sends, and since when.
    pub host: String,
    pub host_name: String,
    pub claimed_at: String,
    /// The owner's id at the provider, bound by pairing. None: not paired.
    pub person: Option<String>,
    /// Their direct messages with the bot, where pairing happened.
    pub dm: String,
    /// Where messages go, unless their agent has a place of its own.
    pub place: ChannelPlace,
    pub places: BTreeMap<String, ChannelPlace>,
    /// Only lines from here on are sent.
    pub since: String,
    pub paused: bool,
    /// Disconnected: the row stays, so that the other nodes learn it.
    pub closed: bool,
    /// What it may be shown, as an agent's clearance says it.
    pub clearance: Clearance,
    pub senders: ChannelSenders,
    pub quiet: Option<QuietHours>,
    pub problem: Option<ChannelProblem>,
    /// The owner's questions are answered there, those from then on. None:
    /// they aren't, which is how every channel begins.
    #[serde(default)]
    pub ask_since: Option<String>,
    /// What an answer may look up besides memories (kind → level, `Sees`).
    #[serde(default)]
    pub sees: BTreeMap<String, String>,
    pub updated_at: String,
}

impl MessagingChannel {
    /// Does it take the owner's questions?
    pub fn answers(&self) -> bool {
        self.sends() && self.ask_since.is_some()
    }

    /// What an answer may look up. What can't be read is off.
    pub fn sees(&self) -> Sees {
        Sees::from_stored(&json!(self.sees).to_string())
    }

    /// Does anything of it go to this place?
    pub fn uses(&self, place: &str) -> bool {
        self.dm == place || self.place.id == place || self.places.values().any(|p| p.id == place)
    }

    /// Is there somewhere to send to?
    pub fn sends(&self) -> bool {
        !self.closed && !self.paused && self.person.is_some()
    }

    /// Where this agent's lines go.
    pub fn place_of(&self, agent: &str) -> &ChannelPlace {
        self.places.get(agent).unwrap_or(&self.place)
    }

    /// WHOSE PLACE THIS IS: the one agent that has it as its own, of those
    /// that `run` (one that is gone can have left its choice behind). Nobody's:
    /// the direct messages, the place all of them write to, and one that two
    /// have.
    pub fn agent_at(&self, place: &str, runs: &dyn Fn(&str) -> bool) -> Option<&str> {
        if place == self.dm || place == self.place.id {
            return None;
        }
        let mut its = self.places.iter().filter(|(a, p)| p.id == place && runs(a));
        let first = its.next()?;
        its.next().is_none().then_some(first.0.as_str())
    }

    /// Not paired: nobody, nowhere.
    pub fn unpair(&mut self) {
        self.person = None;
        self.dm.clear();
        self.place = ChannelPlace::default();
        self.places.clear();
        self.problem = None;
        self.ask_since = None;
        self.sees.clear();
    }
}

/// What a message in an agent's own place did to what that agent was told, or
/// would do once the owner says so.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AskTold {
    /// Offered: to keep these words.
    Keep(String),
    /// Offered: to take this one back (`gd_…`, like all those below).
    Forget(String),
    /// Done. It was kept …
    Kept(String),
    /// … or had been told already …
    Known(String),
    /// … or was taken back.
    Forgot(String),
    /// Undone: what was kept, and what was taken back.
    Unkept(String),
    Unforgot(String),
}

/// What the owner says about it. In a thread the last three are about what was
/// done or offered in it; written outside any, in that place within a day.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tells<'a> {
    /// Keep these words, said then (RFC 3339, UTC, seconds).
    Words(&'a str, &'a str),
    /// Yes to what was offered last, if that was to keep words (said then), or
    /// to take one back.
    Keep(&'a str),
    Forget,
    /// The newest of these things is undone, an undoing too.
    Undo,
}

/// A message taken as a question.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ChannelAsk {
    pub channel: String,
    /// The provider's ids: the message in its place, and the first message
    /// of the thread it is in.
    pub place: String,
    pub message: String,
    pub thread: String,
    /// The message that says it is being looked for, until the answer comes.
    pub sign: Option<String>,
    /// open | sending (its end may have arrived: looked for before it is sent
    /// again) | said (only the sign is left to take away) | done | ours (no
    /// question: a message of the bot's own that began a thread)
    pub state: String,
    /// Its turn of the conversation (`ask_log`).
    pub ask: Option<String>,
    pub at: String,
    /// The agent whose own place it was written in.
    pub agent: Option<String>,
    pub told: Option<AskTold>,
}

/// What becomes of one line in one channel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OutboxRow {
    pub channel: String,
    pub line: String,
    pub agent: String,
    /// What replies to it belong to: the line's `thread`.
    pub thread: String,
    /// waiting | deciding (waits to know what may be shown) | sending |
    /// sent | failed | kept
    pub state: String,
    pub why: Option<String>,
    pub attempts: i64,
    /// Not before.
    pub next_at: String,
    /// When it was first sent, as far as this node knows: it is looked for
    /// from then on, however often that failed since.
    #[serde(default)]
    pub tried_at: Option<String>,
    /// Where it went, and the provider's reference to the first message of
    /// its thread there. While it is `sending`: the thread it was sent into,
    /// none when it was to begin one. It is looked for there.
    pub place: Option<String>,
    pub root: Option<String>,
    pub queued_at: String,
    pub updated_at: String,
}

/// How an attempt at a row ended.
#[derive(Debug, Clone)]
pub enum Sent {
    /// It arrived: the first message of its thread there.
    Yes { root: String },
    /// Not now: why, and when next (RFC 3339, UTC, seconds).
    Later { why: String, next_at: String },
    /// What it may show can't be told yet.
    Deciding { next_at: String },
    /// Its outcome isn't known: looked for before it is sent again.
    Unknown { next_at: String },
    /// It can't be sent.
    Never(String),
    /// It isn't to be sent.
    Kept(String),
}

const COLS: &str = "id, provider, workspace, workspace_name, bot, host, host_name, claimed_at, \
     person, dm, place, places, since, paused, closed, clearance, senders, quiet, problem, updated_at, \
     ask_since, sees";
const ASK_COLS: &str = "channel, place, message, thread, sign, state, ask, at, agent, told";
const OUT_COLS: &str = "channel, line, agent, thread, state, why, attempts, next_at, tried_at, \
     place, root, queued_at, updated_at";

/// The tables, made only where missing.
pub(super) const DDL: &str = "CREATE TABLE IF NOT EXISTS channels (
         id TEXT PRIMARY KEY,
         provider TEXT NOT NULL,
         workspace TEXT NOT NULL DEFAULT '',
         workspace_name TEXT NOT NULL DEFAULT '',
         bot TEXT NOT NULL DEFAULT '',
         host TEXT NOT NULL,
         host_name TEXT NOT NULL DEFAULT '',
         claimed_at TEXT NOT NULL,
         person TEXT,
         dm TEXT NOT NULL DEFAULT '',
         place TEXT NOT NULL DEFAULT '{}',
         places TEXT NOT NULL DEFAULT '{}',
         since TEXT NOT NULL,
         paused INTEGER NOT NULL DEFAULT 0,
         closed INTEGER NOT NULL DEFAULT 0,
         clearance TEXT NOT NULL DEFAULT '{\"memory\":\"none\"}',
         senders TEXT NOT NULL DEFAULT '\"all\"',
         quiet TEXT,
         problem TEXT,
         updated_at TEXT NOT NULL
     );
     CREATE TABLE IF NOT EXISTS channel_outbox (
         channel TEXT NOT NULL,
         line TEXT NOT NULL,
         agent TEXT NOT NULL DEFAULT '',
         thread TEXT NOT NULL DEFAULT '',
         state TEXT NOT NULL,
         why TEXT,
         attempts INTEGER NOT NULL DEFAULT 0,
         next_at TEXT NOT NULL,
         tried_at TEXT,
         place TEXT,
         root TEXT,
         queued_at TEXT NOT NULL,
         updated_at TEXT NOT NULL,
         PRIMARY KEY (channel, line)
     );
     CREATE INDEX IF NOT EXISTS idx_channel_outbox_open ON channel_outbox(channel, state, next_at);
     CREATE INDEX IF NOT EXISTS idx_channel_outbox_thread ON channel_outbox(channel, thread);
     CREATE INDEX IF NOT EXISTS idx_channel_outbox_line ON channel_outbox(line);";

/// The questions' table (v90); the columns beside it are `ASK_COLUMNS`.
pub(super) const ASK_DDL: &str = "CREATE TABLE IF NOT EXISTS channel_asks (
         channel TEXT NOT NULL,
         place TEXT NOT NULL,
         message TEXT NOT NULL,
         thread TEXT NOT NULL,
         sign TEXT,
         state TEXT NOT NULL,
         ask TEXT,
         at TEXT NOT NULL,
         PRIMARY KEY (channel, place, message)
     );
     CREATE INDEX IF NOT EXISTS idx_channel_asks_thread ON channel_asks(channel, place, thread);";
pub(super) const ASK_COLUMNS: &[(&str, &str, &str)] = &[
    ("channels", "ask_since", "TEXT"),
    ("channels", "sees", "TEXT NOT NULL DEFAULT '{}'"),
];
/// v91: an agent's own place.
pub(super) const ASK_AGENT_COLUMNS: &[(&str, &str, &str)] = &[
    ("channel_asks", "agent", "TEXT"),
    ("channel_asks", "told", "TEXT"),
];

fn short(text: &str, most: usize) -> String {
    one_line(text).chars().take(most).collect()
}

fn row_to_channel(r: &rusqlite::Row<'_>) -> rusqlite::Result<MessagingChannel> {
    let text = |i: usize| r.get::<_, String>(i);
    let clearance = text(15)?;
    let senders = text(16)?;
    Ok(MessagingChannel {
        id: r.get(0)?,
        provider: r.get(1)?,
        workspace: r.get(2)?,
        workspace_name: r.get(3)?,
        bot: r.get(4)?,
        host: r.get(5)?,
        host_name: r.get(6)?,
        claimed_at: r.get(7)?,
        person: r.get(8)?,
        dm: r.get(9)?,
        place: serde_json::from_str(&text(10)?).unwrap_or_default(),
        places: serde_json::from_str(&text(11)?).unwrap_or_default(),
        since: r.get(12)?,
        paused: r.get::<_, i64>(13)? != 0,
        closed: r.get::<_, i64>(14)? != 0,
        // what can't be read shows nothing, and sends for no one
        clearance: Clearance::from_stored(&clearance),
        senders: serde_json::from_str(&senders).unwrap_or(ChannelSenders::Only(Vec::new())),
        quiet: r
            .get::<_, Option<String>>(17)?
            .and_then(|q| serde_json::from_str(&q).ok()),
        problem: r
            .get::<_, Option<String>>(18)?
            .and_then(|p| serde_json::from_str(&p).ok()),
        updated_at: r.get(19)?,
        ask_since: r.get(20)?,
        sees: serde_json::from_str(&text(21)?).unwrap_or_default(),
    })
}

fn row_to_ask(r: &rusqlite::Row<'_>) -> rusqlite::Result<ChannelAsk> {
    Ok(ChannelAsk {
        channel: r.get(0)?,
        place: r.get(1)?,
        message: r.get(2)?,
        thread: r.get(3)?,
        sign: r.get(4)?,
        state: r.get(5)?,
        ask: r.get(6)?,
        at: r.get(7)?,
        agent: r.get(8)?,
        told: r
            .get::<_, Option<String>>(9)?
            .and_then(|t| serde_json::from_str(&t).ok()),
    })
}

fn row_to_out(r: &rusqlite::Row<'_>) -> rusqlite::Result<OutboxRow> {
    Ok(OutboxRow {
        channel: r.get(0)?,
        line: r.get(1)?,
        agent: r.get(2)?,
        thread: r.get(3)?,
        state: r.get(4)?,
        why: r.get(5)?,
        attempts: r.get(6)?,
        next_at: r.get(7)?,
        tried_at: r.get(8)?,
        place: r.get(9)?,
        root: r.get(10)?,
        queued_at: r.get(11)?,
        updated_at: r.get(12)?,
    })
}

fn channel_in(conn: &Connection, id: &str) -> Result<Option<MessagingChannel>> {
    conn.query_row(
        &format!("SELECT {COLS} FROM channels WHERE id = ?1"),
        [id],
        row_to_channel,
    )
    .optional()
    .map_err(Into::into)
}

fn out_in(conn: &Connection, channel: &str, line: &str) -> Result<Option<OutboxRow>> {
    conn.query_row(
        &format!("SELECT {OUT_COLS} FROM channel_outbox WHERE channel = ?1 AND line = ?2"),
        [channel, line],
        row_to_out,
    )
    .optional()
    .map_err(Into::into)
}

fn put_channel(conn: &Connection, c: &MessagingChannel) -> Result<()> {
    conn.execute(
        &format!(
            "INSERT OR REPLACE INTO channels ({COLS}) VALUES
             (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19,
              ?20, ?21, ?22)"
        ),
        rusqlite::params![
            c.id,
            c.provider,
            c.workspace,
            short(&c.workspace_name, NAME_CHARS),
            c.bot,
            c.host,
            short(&c.host_name, NAME_CHARS),
            c.claimed_at,
            c.person,
            c.dm,
            json!(c.place).to_string(),
            json!(c.places).to_string(),
            c.since,
            c.paused as i64,
            c.closed as i64,
            json!(c.clearance).to_string(),
            json!(c.senders).to_string(),
            c.quiet.as_ref().map(|q| json!(q).to_string()),
            c.problem.as_ref().map(|p| json!(p).to_string()),
            c.updated_at,
            c.ask_since,
            json!(c.sees).to_string(),
        ],
    )?;
    Ok(())
}

fn put_out(conn: &Connection, r: &OutboxRow) -> Result<()> {
    conn.execute(
        &format!(
            "INSERT OR REPLACE INTO channel_outbox ({OUT_COLS}) VALUES
             (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)"
        ),
        rusqlite::params![
            r.channel,
            r.line,
            r.agent,
            r.thread,
            r.state,
            r.why.as_deref().map(|w| short(w, WHY_CHARS)),
            r.attempts,
            r.next_at,
            r.tried_at,
            r.place,
            r.root,
            r.queued_at,
            r.updated_at,
        ],
    )?;
    Ok(())
}

fn at_offset(seconds: i64) -> String {
    (chrono::Utc::now() + chrono::Duration::seconds(seconds))
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// The clock, and always past `held`: a change is newer than what it changes.
fn stamp_past(held: &str) -> String {
    let next = chrono::DateTime::parse_from_rfc3339(held)
        .map(|t| t.with_timezone(&chrono::Utc) + chrono::Duration::seconds(1))
        .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
        .unwrap_or_default();
    now_utc().max(next)
}

/// Does the channel stand as the caller saw it, and is the place whose it was?
fn stands(
    conn: &Connection,
    seen: &MessagingChannel,
    row: &ChannelAsk,
    runs: &dyn Fn(&str) -> bool,
) -> Result<bool> {
    Ok(channel_in(conn, &seen.id)?.is_some_and(|c| {
        c.answers()
            && c.uses(&row.place)
            && c.host == seen.host
            && c.claimed_at == seen.claimed_at
            && c.person == seen.person
            && c.ask_since == seen.ask_since
            && c.agent_at(&row.place, runs) == row.agent.as_deref()
    }))
}

fn asks_in(conn: &Connection, channel: &str, place: &str, thread: &str) -> Result<Vec<ChannelAsk>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {ASK_COLS} FROM channel_asks
         WHERE channel = ?1 AND place = ?2 AND thread = ?3 ORDER BY at DESC, rowid DESC"
    ))?;
    let rows = stmt.query_map([channel, place, thread], row_to_ask)?;
    rows.collect::<std::result::Result<_, _>>()
        .map_err(Into::into)
}

/// Those of the last day in a place, whatever their thread.
fn asks_lately(conn: &Connection, channel: &str, place: &str) -> Result<Vec<ChannelAsk>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {ASK_COLS} FROM channel_asks
         WHERE channel = ?1 AND place = ?2 AND at >= ?3 ORDER BY at DESC, rowid DESC"
    ))?;
    let rows = stmt.query_map([channel, place, &at_offset(-24 * 3600)], row_to_ask)?;
    rows.collect::<std::result::Result<_, _>>()
        .map_err(Into::into)
}

/// Give each of the lines a channel is to send its row. Returns how many.
fn fill(conn: &Connection, c: &MessagingChannel) -> Result<usize> {
    if !c.sends() {
        return Ok(0);
    }
    let late = at_offset(-CHANNEL_WAIT_HOURS * 3600);
    let now = now_utc();
    let found: Vec<(String, String, String, String)> = conn
        .prepare(
            "SELECT id, agent, thread, at FROM agent_log l WHERE at >= ?1
             AND NOT EXISTS (SELECT 1 FROM channel_outbox o WHERE o.channel = ?2 AND o.line = l.id)
             ORDER BY at",
        )?
        .query_map([&c.since, &c.id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })?
        .collect::<std::result::Result<_, _>>()?;
    let mut made = 0;
    for (line, agent, thread, at) in found {
        if !c.senders.include(&agent) {
            continue;
        }
        let too_late = at < late;
        put_out(
            conn,
            &OutboxRow {
                channel: c.id.clone(),
                line,
                agent,
                thread,
                state: if too_late { "kept" } else { "waiting" }.into(),
                why: too_late.then(|| "it was more than a day old when it got here".into()),
                attempts: 0,
                next_at: now.clone(),
                tried_at: None,
                place: None,
                root: None,
                queued_at: now.clone(),
                updated_at: now.clone(),
            },
        )?;
        made += 1;
    }
    Ok(made)
}

impl Store {
    pub fn channels(&self) -> Result<Vec<MessagingChannel>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(&format!("SELECT {COLS} FROM channels ORDER BY id"))?;
        let rows = stmt.query_map([], row_to_channel)?;
        rows.collect::<std::result::Result<_, _>>()
            .map_err(Into::into)
    }

    pub fn channel(&self, id: &str) -> Result<Option<MessagingChannel>> {
        channel_in(&self.lock(), id)
    }

    /// Connect a channel on this node, `new.host`. What is held is kept when
    /// it is the same account and bot, its pairing and choices with it.
    pub fn channel_claim(&self, actor: &Actor, new: &MessagingChannel) -> Result<MessagingChannel> {
        let mut conn = self.lock();
        let conn = conn.transaction()?;
        let held = channel_in(&conn, &new.id)?;
        let mut row = new.clone();
        if let Some(held) = held {
            row.updated_at = stamp_past(&held.updated_at);
            row.claimed_at = stamp_past(&held.claimed_at);
            let same = !held.closed && held.workspace == new.workspace && held.bot == new.bot;
            if same {
                // a token entered again on the same node claims nothing anew
                if held.host == new.host {
                    row.claimed_at = held.claimed_at;
                }
                row.person = held.person;
                row.dm = held.dm;
                row.place = held.place;
                row.places = held.places;
                row.since = held.since;
                row.paused = held.paused;
                row.clearance = held.clearance;
                row.senders = held.senders;
                row.quiet = held.quiet;
                row.sees = held.sees;
                // another node begins with what is asked from now on
                row.ask_since = held.ask_since.map(|since| match held.host == new.host {
                    true => since,
                    false => now_utc(),
                });
            } else {
                forget_asks(&conn, &new.id)?;
            }
        }
        put_channel(&conn, &row)?;
        self.channel_noted(&conn, actor, &row, "connected")?;
        conn.commit()?;
        Ok(row)
    }

    /// THE OWNER'S CHANGE of a channel this node hosts, over what is held, in
    /// one store operation. `drop`: why the lines still waiting aren't sent.
    /// `afresh`: what counts from now on is only what comes from now on; the
    /// lines that waited to be found are found first, by the rules before it.
    pub fn channel_change(
        &self,
        actor: &Actor,
        id: &str,
        host: &str,
        what: &str,
        (afresh, drop): (bool, Option<&str>),
        change: impl FnOnce(&mut MessagingChannel) -> Result<()>,
    ) -> Result<MessagingChannel> {
        let mut conn = self.lock();
        let conn = conn.transaction()?;
        let held = channel_in(&conn, id)?
            .filter(|c| !c.closed)
            .ok_or_else(|| anyhow!("{id} isn't connected"))?;
        if held.host != host {
            bail!(
                "{id} is connected on {}: change it there",
                if held.host_name.is_empty() {
                    "another of your nodes"
                } else {
                    &held.host_name
                }
            );
        }
        let mut next = held.clone();
        change(&mut next)?;
        next.updated_at = stamp_past(&held.updated_at);
        if afresh {
            fill(&conn, &held)?;
            next.since = now_utc();
        }
        if let Some(why) = drop {
            conn.execute(
                "UPDATE channel_outbox SET state = 'kept', why = ?2, updated_at = ?3
                 WHERE channel = ?1 AND state IN ('waiting', 'deciding')",
                rusqlite::params![id, why, now_utc()],
            )?;
            // one going out right now says so itself if it arrives (`settle`)
            conn.execute(
                "UPDATE channel_outbox SET state = 'failed', updated_at = ?3,
                     why = ?2 || ' before it was known whether it arrived'
                 WHERE channel = ?1 AND state = 'sending'",
                rusqlite::params![id, why, now_utc()],
            )?;
        }
        // what waits of an agent that no longer sends
        let waiting: Vec<(String, String)> = conn
            .prepare(
                "SELECT line, agent FROM channel_outbox
                 WHERE channel = ?1 AND state IN ('waiting', 'deciding')",
            )?
            .query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<std::result::Result<_, _>>()?;
        for (line, _) in waiting.iter().filter(|(_, a)| !next.senders.include(a)) {
            conn.execute(
                "UPDATE channel_outbox SET state = 'kept', why = ?3, updated_at = ?4
                 WHERE channel = ?1 AND line = ?2",
                [id, line, NOT_ITS, &now_utc()],
            )?;
        }
        // someone else's conversations aren't this person's to carry on
        if next.person != held.person {
            forget_asks(&conn, id)?;
        }
        put_channel(&conn, &next)?;
        self.channel_noted(&conn, actor, &next, what)?;
        conn.commit()?;
        Ok(next)
    }

    fn channel_noted(
        &self,
        conn: &Connection,
        actor: &Actor,
        row: &MessagingChannel,
        what: &str,
    ) -> Result<()> {
        journal_row(conn, actor, "channel", "channels", &row.id, what)?;
        record_mutation(
            conn,
            actor,
            "channel_changed",
            &format!("channel_changed:{}", uuid::Uuid::new_v4().simple()),
            &json!({"id": row.id, "what": what}),
        )
        .map(|_| ())
    }

    /// Why nothing is sent, in the whole channel or to one place.
    /// Hearthloom's own finding, so it is neither journaled nor recorded as a
    /// change. Refused tokens stay the problem whatever else goes wrong:
    /// only tokens that pass their check end it (`channel_tokens_good`, or
    /// new ones, `channel_claim`).
    pub fn channel_problem(
        &self,
        id: &str,
        host: &str,
        why: &str,
        place: Option<&str>,
        tokens: bool,
    ) -> Result<bool> {
        self.problem_is(id, host, |held| {
            if let Some(refused) = held.filter(|p| p.tokens && !tokens) {
                return Some(refused);
            }
            Some(ChannelProblem {
                why: short(why, WHY_CHARS),
                at: now_utc(),
                place: place.map(String::from),
                tokens,
            })
        })
    }

    /// Something arrived at this place: what kept it is over. What keeps
    /// another place isn't, and neither are refused tokens: they can be good
    /// for sending and not for the rest.
    pub fn channel_works(&self, id: &str, host: &str, place: &str) -> Result<bool> {
        self.problem_is(id, host, |held| {
            held.filter(|p| p.tokens || !p.holds(place))
        })
    }

    /// The tokens held passed their whole check.
    pub fn channel_tokens_good(&self, id: &str, host: &str) -> Result<bool> {
        self.problem_is(id, host, |held| held.filter(|p| !p.tokens))
    }

    /// TAKE A MESSAGE AS A QUESTION, once: false when it was taken before, or
    /// the channel no longer stands as the caller saw it. `row`: where it was
    /// written, and whose place that was. `runs`: is this an agent there is?
    pub fn channel_ask_take(
        &self,
        seen: &MessagingChannel,
        row: &ChannelAsk,
        runs: &dyn Fn(&str) -> bool,
    ) -> Result<bool> {
        let mut conn = self.lock();
        let conn = conn.transaction()?;
        let taken = stands(&conn, seen, row, runs)?
            && conn.execute(
                "INSERT OR IGNORE INTO channel_asks
                     (channel, place, message, thread, state, at, agent)
                 VALUES (?1, ?2, ?3, ?4, 'open', ?5, ?6)",
                rusqlite::params![
                    seen.id,
                    row.place,
                    row.message,
                    row.thread,
                    now_utc(),
                    row.agent
                ],
            )? > 0;
        conn.commit()?;
        Ok(taken)
    }

    /// WHAT THE OWNER SAYS IN AN AGENT'S OWN PLACE CHANGES WHAT IT WAS TOLD,
    /// while the channel stands as the caller saw it and this message is being
    /// dealt with. What was done is kept with the message in the same store
    /// operation, so it is done once and can be said after a restart. None:
    /// there is nothing this applies to. An error is a limit, in words for
    /// the owner, or this node's own.
    pub fn channel_ask_tells(
        &self,
        actor: &Actor,
        seen: &MessagingChannel,
        row: &ChannelAsk,
        runs: &dyn Fn(&str) -> bool,
        tells: Tells<'_>,
    ) -> Result<Option<(AskTold, Guidance)>> {
        let Some(agent) = row.agent.clone() else {
            return Ok(None);
        };
        let mut conn = self.lock();
        let conn = conn.transaction()?;
        let rows = match row.thread == row.message {
            false => asks_in(&conn, &row.channel, &row.place, &row.thread)?,
            // not in a thread, it is about what was said in any, lately
            true => asks_lately(&conn, &row.channel, &row.place)?,
        };
        let open = |r: &ChannelAsk| r.message == row.message && r.state == "open";
        if !rows.iter().any(open) || !stands(&conn, seen, row, runs)? {
            return Ok(None);
        }
        // what earlier messages did or offered, the newest first
        let before: Vec<&AskTold> = (rows.iter())
            .filter(|r| r.message != row.message && r.agent == row.agent)
            .filter_map(|r| r.told.as_ref())
            .collect();
        let keep = |words: &str, at: &str| -> Result<(AskTold, Guidance)> {
            let new = NewGuidance {
                agent: agent.clone(),
                words: words.into(),
                via: row.channel.clone(),
                place: row.place.clone(),
                at: Some(at.into()),
                replaces: None,
            };
            Ok(match guidance::add(&conn, actor, &new)? {
                Told::Kept(g) => (AskTold::Kept(g.id.clone()), g),
                Told::Known(g) => (AskTold::Known(g.id.clone()), g),
            })
        };
        // one of this agent's, going by it now or not
        let its = |id: &str, live: bool| -> Result<bool> {
            let held = guidance::one(&conn, id)?;
            Ok(held.is_some_and(|g| g.agent_id == agent && g.live == live))
        };
        let done = match tells {
            Tells::Words(words, at) => Some(keep(words, at)?),
            Tells::Keep(at) => match before.first() {
                Some(AskTold::Keep(words)) => Some(keep(words, at)?),
                _ => None,
            },
            Tells::Forget => match before.first() {
                Some(AskTold::Forget(id)) if its(id, true)? => {
                    guidance::take_back(&conn, actor, id)?.map(|g| (AskTold::Forgot(id.clone()), g))
                }
                _ => None,
            },
            // THE NEWEST THING ALONE: one before it, which the owner isn't
            // thinking of, is never undone in its place
            Tells::Undo => match before.first() {
                None => None,
                Some(AskTold::Kept(id) | AskTold::Unforgot(id)) if its(id, true)? => {
                    guidance::take_back(&conn, actor, id)?.map(|g| (AskTold::Unkept(id.clone()), g))
                }
                Some(AskTold::Forgot(id) | AskTold::Unkept(id)) if its(id, false)? => {
                    guidance::put_back(&conn, actor, id)?
                        .map(|g| (AskTold::Unforgot(id.clone()), g))
                }
                Some(AskTold::Keep(_) | AskTold::Forget(_)) => {
                    bail!("that was only asked, and nothing was done yet")
                }
                Some(AskTold::Known(_)) => {
                    bail!("it had been told that before, so there is nothing to undo")
                }
                Some(_) => bail!("something else was done with it since"),
            },
        };
        if let Some((told, _)) = &done {
            conn.execute(
                "UPDATE channel_asks SET told = ?4
                 WHERE channel = ?1 AND place = ?2 AND message = ?3",
                rusqlite::params![row.channel, row.place, row.message, json!(told).to_string()],
            )?;
        }
        conn.commit()?;
        Ok(done)
    }

    /// WORK ASKED FOR IN AN AGENT'S OWN PLACE becomes a job of that agent's
    /// only while the channel stands as the caller saw it and the place is
    /// still that agent's. What is behind a job takes a while to read, so this
    /// is asked in the store operation that makes it. None: no longer.
    pub fn channel_ask_job(
        &self,
        actor: &Actor,
        seen: &MessagingChannel,
        row: &ChannelAsk,
        runs: &dyn Fn(&str) -> bool,
        job: &NewAgentTask<'_>,
    ) -> Result<Option<AgentTaskRow>> {
        let id = {
            let mut conn = self.lock();
            let conn = conn.transaction()?;
            let its = job.agent_id.is_some() && job.agent_id == row.agent.as_deref();
            if !its || !stands(&conn, seen, row, runs)? {
                return Ok(None);
            }
            let id = Self::insert_agent_task(&conn, actor, job)?;
            conn.commit()?;
            id
        };
        self.agent_task(&id)
    }

    /// Keep what is known of it since: `sign`, `ask`, `state` and `told` as
    /// they are.
    pub fn channel_ask_note(&self, row: &ChannelAsk) -> Result<()> {
        self.lock().execute(
            "UPDATE channel_asks SET sign = ?4, ask = ?5, state = ?6, told = ?7
             WHERE channel = ?1 AND place = ?2 AND message = ?3",
            rusqlite::params![
                row.channel,
                row.place,
                row.message,
                row.sign,
                row.ask,
                row.state,
                row.told.as_ref().map(|t| json!(t).to_string()),
            ],
        )?;
        Ok(())
    }

    /// The questions of one thread, the newest first.
    pub fn channel_asks_in(
        &self,
        channel: &str,
        place: &str,
        thread: &str,
    ) -> Result<Vec<ChannelAsk>> {
        asks_in(&self.lock(), channel, place, thread)
    }

    /// Those of the last day in a place, whatever their thread, the newest
    /// first.
    pub fn channel_asks_lately(&self, channel: &str, place: &str) -> Result<Vec<ChannelAsk>> {
        asks_lately(&self.lock(), channel, place)
    }

    /// A message of the bot's own began a thread: a reply there is for it.
    pub fn channel_ours(&self, channel: &str, place: &str, message: &str) -> Result<()> {
        self.lock().execute(
            "INSERT OR IGNORE INTO channel_asks (channel, place, message, thread, state, at)
             VALUES (?1, ?2, ?3, ?3, 'ours', ?4)",
            [channel, place, message, &now_utc()],
        )?;
        Ok(())
    }

    /// Those taken and not ended.
    pub fn channel_asks_open(&self, channel: &str) -> Result<Vec<ChannelAsk>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(&format!(
            "SELECT {ASK_COLS} FROM channel_asks WHERE channel = ?1
             AND state NOT IN ('done', 'ours') ORDER BY at, rowid"
        ))?;
        let rows = stmt.query_map([channel], row_to_ask)?;
        rows.collect::<std::result::Result<_, _>>()
            .map_err(Into::into)
    }

    /// Forget what was asked in a channel more than `days` ago: which
    /// messages were taken, and the conversations of `asker` whose last
    /// question is as old. One the owner carried on themselves in Ask has
    /// turns of theirs: it stays, as theirs do. Returns the turns deleted.
    pub fn channel_asks_forget(&self, channel: &str, asker: &str, days: i64) -> Result<usize> {
        let before = at_offset(-days * 24 * 3600);
        let mut conn = self.lock();
        let conn = conn.transaction()?;
        conn.execute(
            "DELETE FROM channel_asks WHERE channel = ?1 AND at < ?2",
            [channel, &before],
        )?;
        let gone = conn.execute(
            "DELETE FROM ask_log WHERE COALESCE(thread, id) IN (
                 SELECT COALESCE(thread, id) FROM ask_log GROUP BY 1
                 HAVING SUM(COALESCE(asked_by, '') != ?1) = 0 AND MAX(ts) < ?2)",
            [asker, &before],
        )?;
        conn.commit()?;
        Ok(gone)
    }

    /// WHAT A PLACE'S THREAD IS ABOUT: the threads of the log that stand in
    /// it, the jobs asked for there among them, and the lines sent there. The
    /// newest first, both.
    pub fn outbox_about(
        &self,
        channel: &str,
        place: &str,
        root: &str,
    ) -> Result<(Vec<String>, Vec<String>)> {
        let conn = self.lock();
        let sent: Vec<(String, String)> = conn
            .prepare(
                "SELECT thread, line FROM channel_outbox
                 WHERE channel = ?1 AND place = ?2 AND root = ?3 AND state = 'sent'
                 ORDER BY updated_at DESC, line",
            )?
            .query_map([channel, place, root], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<std::result::Result<_, _>>()?;
        let asked: Vec<String> = conn
            .prepare(
                "SELECT t.id FROM channel_asks a JOIN agent_tasks t ON t.ask_id = a.ask
                 WHERE a.channel = ?1 AND a.place = ?2 AND a.thread = ?3
                 ORDER BY t.created_at DESC, t.rowid DESC",
            )?
            .query_map([channel, place, root], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?;
        let (of, lines): (Vec<String>, Vec<String>) = sent.into_iter().unzip();
        let mut threads: Vec<String> = Vec::new();
        for thread in of.into_iter().chain(asked) {
            if !threads.contains(&thread) {
                threads.push(thread);
            }
        }
        Ok((threads, lines))
    }

    fn problem_is(
        &self,
        id: &str,
        host: &str,
        now: impl FnOnce(Option<ChannelProblem>) -> Option<ChannelProblem>,
    ) -> Result<bool> {
        let conn = self.lock();
        let Some(mut c) = channel_in(&conn, id)?.filter(|c| c.host == host) else {
            return Ok(false);
        };
        let next = now(c.problem.clone());
        let said = |p: &Option<ChannelProblem>| p.clone().map(|p| (p.why, p.place, p.tokens));
        if said(&c.problem) == said(&next) {
            return Ok(false);
        }
        c.problem = next;
        c.updated_at = stamp_past(&c.updated_at);
        put_channel(&conn, &c)?;
        Ok(true)
    }

    /// Give the lines this node is to send their rows.
    pub fn outbox_fill(&self, id: &str, host: &str) -> Result<usize> {
        let mut conn = self.lock();
        let conn = conn.transaction()?;
        let Some(c) = channel_in(&conn, id)?.filter(|c| c.host == host) else {
            return Ok(0);
        };
        let made = fill(&conn, &c)?;
        conn.commit()?;
        Ok(made)
    }

    /// The next one due that `held` doesn't name (it asks nothing of the
    /// store): first what may have been sent already, then the oldest line.
    /// While it isn't known whether one arrived, the rest of its thread waits:
    /// it may be the one they belong under.
    pub fn outbox_next(
        &self,
        id: &str,
        held: impl Fn(&OutboxRow) -> bool,
    ) -> Result<Option<OutboxRow>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(&format!(
            "SELECT {OUT_COLS} FROM channel_outbox o
             WHERE channel = ?1 AND state IN ('waiting', 'deciding', 'sending')
               AND next_at <= ?2
               AND (state = 'sending' OR thread = '' OR NOT EXISTS (
                 SELECT 1 FROM channel_outbox u
                 WHERE u.channel = o.channel AND u.thread = o.thread AND u.state = 'sending'))
             ORDER BY state = 'sending' DESC,
               (SELECT at FROM agent_log WHERE id = o.line),
               -- within one second: a run's start, what came in it, its end
               (SELECT CASE moment WHEN 'started' THEN 0 WHEN 'finished' THEN 2
                  WHEN 'didnt_finish' THEN 2 ELSE 1 END
                FROM agent_log WHERE id = o.line),
               line"
        ))?;
        let rows = stmt.query_map([id, &now_utc()], row_to_out)?;
        for row in rows {
            let row = row?;
            if !held(&row) {
                return Ok(Some(row));
            }
        }
        Ok(None)
    }

    /// TAKE A ROW TO SEND IT, right before the request: marked `sending` only
    /// while the channel still stands as the caller saw it (this node its
    /// host, not paused, the same person), in the same store operation.
    /// `root`: the thread it is sent into.
    pub fn outbox_take(
        &self,
        row: &OutboxRow,
        seen: &MessagingChannel,
        place: &str,
        root: Option<&str>,
    ) -> Result<bool> {
        let mut conn = self.lock();
        let conn = conn.transaction()?;
        let stands = channel_in(&conn, &row.channel)?.is_some_and(|c| {
            c.sends()
                && c.host == seen.host
                && c.claimed_at == seen.claimed_at
                && c.person == seen.person
                && c.senders.include(&row.agent)
                && c.clearance == seen.clearance
                && c.place_of(&row.agent).id == place
        });
        let taken = stands
            && conn.execute(
                "UPDATE channel_outbox SET state = 'sending', attempts = attempts + 1,
                     tried_at = COALESCE(tried_at, ?4), place = ?3, root = ?6,
                     updated_at = ?4
                 WHERE channel = ?1 AND line = ?2 AND state = ?5",
                rusqlite::params![row.channel, row.line, place, now_utc(), row.state, root],
            )? > 0;
        conn.commit()?;
        Ok(taken)
    }

    /// What came of it.
    pub fn outbox_settle(&self, row: &OutboxRow, outcome: &Sent) -> Result<()> {
        let conn = self.lock();
        let Some(mut now) = out_in(&conn, &row.channel, &row.line)?
            // that it arrived is true however it ended
            .filter(|r| {
                !ENDED.contains(&r.state.as_str())
                    || (matches!(outcome, Sent::Yes { .. }) && r.state != "sent")
            })
        else {
            return Ok(());
        };
        let (state, why, next_at) = match outcome {
            Sent::Yes { root } => {
                now.root = Some(root.clone());
                ("sent", None, None)
            }
            Sent::Later { why, next_at } => ("waiting", Some(why.clone()), Some(next_at)),
            Sent::Deciding { next_at } => ("deciding", None, Some(next_at)),
            Sent::Unknown { next_at } => ("sending", None, Some(next_at)),
            Sent::Never(why) => ("failed", Some(why.clone()), None),
            Sent::Kept(why) => ("kept", Some(why.clone()), None),
        };
        now.state = state.into();
        now.why = why;
        if let Some(at) = next_at {
            now.next_at = at.clone();
        }
        now.updated_at = stamp_past(&now.updated_at);
        put_out(&conn, &now)
    }

    /// The first message of a thread already begun in this place: where a
    /// line of it went, or the thread the job was asked for in.
    pub fn outbox_root(&self, channel: &str, place: &str, thread: &str) -> Result<Option<String>> {
        let conn = self.lock();
        let begun: Option<String> = conn
            .query_row(
                "SELECT root FROM channel_outbox
                 WHERE channel = ?1 AND thread = ?3 AND place = ?2 AND state = 'sent'
                   AND root IS NOT NULL
                 ORDER BY updated_at DESC LIMIT 1",
                [channel, place, thread],
                |r| r.get(0),
            )
            .optional()?;
        if begun.is_some() {
            return Ok(begun);
        }
        conn.query_row(
            "SELECT a.thread FROM agent_tasks t JOIN channel_asks a ON a.ask = t.ask_id
             WHERE t.id = ?3 AND a.channel = ?1 AND a.place = ?2 LIMIT 1",
            [channel, place, thread],
            |r| r.get(0),
        )
        .optional()
        .map_err(Into::into)
    }

    /// Its first message is gone: the next one begins a new thread.
    pub fn outbox_root_gone(&self, channel: &str, place: &str, thread: &str) -> Result<()> {
        let conn = self.lock();
        conn.execute(
            "UPDATE channel_outbox SET root = NULL
             WHERE channel = ?1 AND thread = ?3 AND place = ?2 AND state = 'sent'",
            [channel, place, thread],
        )?;
        conn.execute(
            "UPDATE channel_asks SET ask = NULL WHERE channel = ?1 AND place = ?2
               AND ask = (SELECT ask_id FROM agent_tasks WHERE id = ?3)",
            [channel, place, thread],
        )?;
        Ok(())
    }

    /// What became of these lines, by line, in every channel.
    pub fn outbox_of(&self, lines: &[String]) -> Result<BTreeMap<String, Vec<OutboxRow>>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(&format!(
            "SELECT {OUT_COLS} FROM channel_outbox WHERE line = ?1 ORDER BY channel"
        ))?;
        let mut out: BTreeMap<String, Vec<OutboxRow>> = BTreeMap::new();
        for line in lines {
            let rows: Vec<OutboxRow> = stmt
                .query_map([line], row_to_out)?
                .collect::<std::result::Result<_, _>>()?;
            if !rows.is_empty() {
                out.insert(line.clone(), rows);
            }
        }
        Ok(out)
    }

    /// The rows still open and those that failed in the last day. NEVER TO BE
    /// COUNTED AS THEY ARE: the vault's lines have rows too. Whoever counts
    /// them asks what the channel may be told of each (the daemon's
    /// `channels::counts`).
    pub fn outbox_open(&self, channel: &str) -> Result<Vec<OutboxRow>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(&format!(
            "SELECT {OUT_COLS} FROM channel_outbox WHERE channel = ?1
               AND (state IN ('waiting', 'deciding', 'sending')
                 OR (state = 'failed' AND updated_at >= ?2))"
        ))?;
        let rows = stmt.query_map([channel, &at_offset(-24 * 3600)], row_to_out)?;
        rows.collect::<std::result::Result<_, _>>()
            .map_err(Into::into)
    }

    /// When a line was last sent.
    pub fn outbox_last_sent(&self, channel: &str) -> Result<Option<String>> {
        self.lock()
            .query_row(
                "SELECT MAX(updated_at) FROM channel_outbox WHERE channel = ?1 AND state = 'sent'",
                [channel],
                |r| r.get(0),
            )
            .map_err(Into::into)
    }

    /// Forget the rows of lines no longer kept.
    pub fn outbox_trim(&self) -> Result<usize> {
        Ok(self.lock().execute(
            "DELETE FROM channel_outbox WHERE queued_at < ?1
               AND NOT EXISTS (SELECT 1 FROM agent_log WHERE id = channel_outbox.line)",
            [super::log_cutoff()],
        )?)
    }

    /// The leg's page: the channels past their cursor and the outbox past its
    /// own, under one (`<channels'>|<outbox's>`).
    pub fn channels_since(&self, since: &str, limit: usize) -> Result<Value> {
        let conn = self.lock();
        let (of_channels, of_rows) = since.split_once('|').unwrap_or_default();
        let mut next: Vec<String> = Vec::new();
        for (table, since) in [("channels", of_channels), ("channel_outbox", of_rows)] {
            next.push(super::page_cursor(
                &conn,
                "synced_at",
                &format!("FROM {table} WHERE synced_at > ?1"),
                since,
                limit,
            )?);
        }
        let past = "WHERE synced_at > ?1 AND synced_at <= ?2 ORDER BY synced_at";
        let channels: Vec<MessagingChannel> = conn
            .prepare(&format!("SELECT {COLS} FROM channels {past}"))?
            .query_map([of_channels, &next[0]], row_to_channel)?
            .collect::<std::result::Result<_, _>>()?;
        let rows: Vec<OutboxRow> = conn
            .prepare(&format!("SELECT {OUT_COLS} FROM channel_outbox {past}"))?
            .query_map([of_rows, &next[1]], row_to_out)?
            .collect::<std::result::Result<_, _>>()?;
        // nothing new: the caller's own (never a bare `|`)
        let next = if next[0] == of_channels && next[1] == of_rows {
            since.to_string()
        } else {
            next.join("|")
        };
        Ok(json!({"channels": channels, "outbox": rows, "next": next}))
    }

    /// Take a peer's page (one of the owner's own nodes). A channel: the later
    /// claim, then the later change. An outbox row: the later change, and an
    /// ended one stays ended. Counts only what it changed.
    pub fn channels_apply(&self, batch: &Value) -> Result<usize> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let mut applied = 0;
        for item in batch["channels"].as_array().into_iter().flatten() {
            let Ok(c) = serde_json::from_value::<MessagingChannel>(item.clone()) else {
                continue;
            };
            if !named(&c.id) || !takes_stamp(&c.claimed_at) || !takes_stamp(&c.updated_at) {
                continue;
            }
            // Of one change, the copy that says more: a node that held the
            // row before it knew `ask_since` and `sees` has neither, and
            // sends them as unset once it is upgraded.
            let rank = |c: &MessagingChannel| {
                let says = (c.ask_since.is_some(), !c.sees.is_empty());
                let stamps = (c.claimed_at.clone(), c.updated_at.clone());
                (stamps, says, json!(c).to_string())
            };
            let newer = channel_in(&tx, &c.id)?.is_none_or(|mine| rank(&c) > rank(&mine));
            if newer {
                put_channel(&tx, &c)?;
                applied += 1;
            }
        }
        let oldest = super::log_cutoff();
        for item in batch["outbox"].as_array().into_iter().flatten() {
            let Ok(r) = serde_json::from_value::<OutboxRow>(item.clone()) else {
                continue;
            };
            if !named(&r.channel)
                || !r.line.starts_with("al_")
                || r.line.len() > 160
                || !agent_id_shaped(&r.agent)
                || !takes_stamp(&r.updated_at)
                || r.queued_at < oldest
            {
                continue;
            }
            let ended = |r: &OutboxRow| ENDED.contains(&r.state.as_str());
            let form = |r: &OutboxRow| json!(r).to_string();
            let newer = out_in(&tx, &r.channel, &r.line)?.is_none_or(|mine| {
                (ended(&r), &r.updated_at, form(&r)) > (ended(&mine), &mine.updated_at, form(&mine))
            });
            if newer {
                put_out(&tx, &r)?;
                applied += 1;
            }
        }
        tx.commit()?;
        Ok(applied)
    }
}

/// What was asked in a channel belongs to who it was paired with.
fn forget_asks(conn: &Connection, channel: &str) -> Result<()> {
    conn.execute("DELETE FROM channel_asks WHERE channel = ?1", [channel])?;
    Ok(())
}

/// A channel's id: lowercase letters, digits and `_`.
fn named(id: &str) -> bool {
    (1..=40).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

#[cfg(test)]
mod tests {
    use super::super::NewTell;
    use super::*;

    fn test_store() -> (Store, tempfile::TempDir) {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(&tmp.path().join("t.db")).unwrap();
        (store, tmp)
    }

    fn owner() -> Actor {
        Actor::new("human:test")
    }

    fn paired(store: &Store, host: &str) -> MessagingChannel {
        let now = now_utc();
        let new = MessagingChannel {
            id: "chat".into(),
            provider: "chat".into(),
            workspace: "w".into(),
            workspace_name: "Hearth and Co".into(),
            bot: "bot".into(),
            host: host.into(),
            host_name: host.into(),
            claimed_at: now.clone(),
            person: None,
            dm: String::new(),
            place: ChannelPlace::default(),
            places: BTreeMap::new(),
            since: now.clone(),
            paused: false,
            closed: false,
            clearance: Clearance::nothing(),
            senders: ChannelSenders::All,
            quiet: None,
            problem: None,
            ask_since: None,
            sees: BTreeMap::new(),
            updated_at: now,
        };
        store.channel_claim(&owner(), &new).unwrap();
        change(store, host, true, None, |c| {
            c.person = Some("me".into());
            c.dm = "dm".into();
            c.place.id = "dm".into();
        })
    }

    fn change(
        store: &Store,
        host: &str,
        afresh: bool,
        drop: Option<&str>,
        what: impl FnOnce(&mut MessagingChannel),
    ) -> MessagingChannel {
        store
            .channel_change(&owner(), "chat", host, "test", (afresh, drop), |c| {
                what(c);
                Ok(())
            })
            .unwrap()
    }

    fn tells(store: &Store, agent: &str, text: &str) -> String {
        store
            .agent_log_tell(
                &Actor::new("agent:Scout"),
                &NewTell {
                    agent: agent.into(),
                    agent_name: "Scout".into(),
                    text: text.into(),
                    ..Default::default()
                },
            )
            .unwrap()
            .id
    }

    fn state_of(store: &Store, line: &str) -> String {
        store
            .outbox_of(&[line.to_string()])
            .unwrap()
            .get(line)
            .map_or("none".into(), |r| r[0].state.clone())
    }

    fn wait_a_second() {
        std::thread::sleep(std::time::Duration::from_millis(1050));
    }

    /// A line gets one row, whoever asks how often; only its host fills;
    /// one of an agent that doesn't send gets none, and what waited when it
    /// was paused is not sent after a resume.
    #[test]
    fn test_a_line_is_queued_once_and_a_pause_is_not_made_up_for() {
        let (store, _tmp) = test_store();
        paired(&store, "here");
        let line = tells(&store, "ag_scout", "the page is down");
        assert_eq!(store.outbox_fill("chat", "elsewhere").unwrap(), 0);
        assert_eq!(store.outbox_fill("chat", "here").unwrap(), 1);
        assert_eq!(store.outbox_fill("chat", "here").unwrap(), 0);
        change(&store, "here", true, Some("paused"), |c| c.paused = true);
        assert_eq!(state_of(&store, &line), "kept");
        let while_paused = tells(&store, "ag_scout", "still down");
        wait_a_second();
        change(&store, "here", true, None, |c| {
            c.paused = false;
            c.senders = ChannelSenders::Only(vec!["ag_other".into()]);
        });
        let not_its = tells(&store, "ag_scout", "up again");
        let its = tells(&store, "ag_other", "all quiet");
        store.outbox_fill("chat", "here").unwrap();
        let states = [&while_paused, &not_its, &its].map(|l| state_of(&store, l));
        assert_eq!(states, ["none", "none", "waiting"]);
    }

    /// A row is taken to be sent only while the channel stands as it was
    /// looked at, once, and what ended stays so; but that it arrived is true
    /// even past a pause.
    #[test]
    fn test_a_row_is_taken_once_and_only_while_the_channel_stands() {
        let (store, _tmp) = test_store();
        let seen = paired(&store, "here");
        let line = tells(&store, "ag_scout", "the page is down");
        store.outbox_fill("chat", "here").unwrap();
        let row = store.outbox_next("chat", |_| false).unwrap().unwrap();
        let mut other = seen.clone();
        other.person = Some("them".into());
        assert!(!store.outbox_take(&row, &other, "dm", None).unwrap());
        assert!(!store.outbox_take(&row, &seen, "room", None).unwrap());
        assert!(store.outbox_take(&row, &seen, "dm", None).unwrap());
        assert!(!store.outbox_take(&row, &seen, "dm", None).unwrap());
        // what may have been sent comes first at the next look
        assert_eq!(
            store.outbox_next("chat", |_| false).unwrap().unwrap().state,
            "sending"
        );
        change(&store, "here", true, Some("paused"), |c| c.paused = true);
        assert_eq!(state_of(&store, &line), "failed");
        let later = Sent::Later {
            why: "x".into(),
            next_at: now_utc(),
        };
        store.outbox_settle(&row, &later).unwrap();
        assert_eq!(state_of(&store, &line), "failed");
        let root = "m1".to_string();
        store.outbox_settle(&row, &Sent::Yes { root }).unwrap();
        assert_eq!(state_of(&store, &line), "sent");
        let thread = &row.thread;
        assert_eq!(
            store.outbox_root("chat", "dm", thread).unwrap().as_deref(),
            Some("m1")
        );
        assert!(store.outbox_root("chat", "room", thread).unwrap().is_none());
    }

    /// Two nodes: the later claim is the host for both, the old one can
    /// change nothing after, and a row that ended isn't opened by an older
    /// copy. No page holds a word of the line.
    #[test]
    fn test_nodes_agree_on_the_host_and_an_end_stays() {
        let (a, _ta) = test_store();
        let (b, _tb) = test_store();
        let seen = paired(&a, "a");
        tells(&a, "ag_scout", "the page is down");
        a.outbox_fill("chat", "a").unwrap();
        let page = a.channels_since("", 100).unwrap();
        assert!(!page.to_string().contains("page is down"), "{page}");
        assert_eq!(b.channels_apply(&page).unwrap(), 2);
        assert_eq!(b.channels_apply(&page).unwrap(), 0);
        let next = page["next"].as_str().unwrap();
        let after = a.channels_since(next, 100).unwrap();
        assert!(after["channels"].as_array().unwrap().is_empty());

        let row = a.outbox_next("chat", |_| false).unwrap().unwrap();
        a.outbox_take(&row, &seen, "dm", None).unwrap();
        a.outbox_settle(&row, &Sent::Yes { root: "m1".into() })
            .unwrap();
        b.channels_apply(&a.channels_since("", 100).unwrap())
            .unwrap();
        assert_eq!(b.channels_apply(&page).unwrap(), 0);
        assert_eq!(state_of(&b, &row.line), "sent");

        let mut claim = b.channel("chat").unwrap().unwrap();
        (claim.host, claim.host_name) = ("b".into(), "b".into());
        claim.claimed_at = now_utc();
        let claimed = b.channel_claim(&owner(), &claim).unwrap();
        assert_eq!(claimed.person.as_deref(), Some("me"));
        a.channels_apply(&b.channels_since("", 100).unwrap())
            .unwrap();
        assert_eq!(a.channel("chat").unwrap().unwrap().host, "b");
        assert!(a
            .channel_change(&owner(), "chat", "a", "test", (false, None), |_| Ok(()))
            .is_err());
        // the old host's own late word doesn't take it back
        b.channels_apply(&page).unwrap();
        assert_eq!(b.channel("chat").unwrap().unwrap().host, "b");
    }

    /// A page with nothing in it gives back the cursor it was asked with, and
    /// one half can be empty while the other moves.
    #[test]
    fn test_a_page_with_nothing_new_leaves_the_cursor() {
        let (store, _tmp) = test_store();
        for held in ["", "|", "2026-05-01T08:00:00.000Z|"] {
            let page = store.channels_since(held, 100).unwrap();
            assert_eq!(page["next"], held);
        }
        paired(&store, "here");
        let next = store.channels_since("|", 100).unwrap()["next"].clone();
        let next = next.as_str().unwrap();
        assert!(next.len() > 1 && next.ends_with('|'), "{next}");
        assert_eq!(store.channels_since(next, 100).unwrap()["next"], next);
    }

    /// The time of the first attempt stays, whatever happens to the row after.
    #[test]
    fn test_the_first_attempt_is_remembered() {
        let (store, _tmp) = test_store();
        let seen = paired(&store, "here");
        tells(&store, "ag_scout", "the page is down");
        store.outbox_fill("chat", "here").unwrap();
        let next = || store.outbox_next("chat", |_| false).unwrap().unwrap();
        assert_eq!(next().tried_at, None);
        assert!(store.outbox_take(&next(), &seen, "dm", None).unwrap());
        let first = next().tried_at;
        assert!(first.is_some());
        wait_a_second();
        let why = "not taken".to_string();
        let next_at = first.clone().unwrap();
        let later = Sent::Later { why, next_at };
        store.outbox_settle(&next(), &later).unwrap();
        assert!(store.outbox_take(&next(), &seen, "dm", None).unwrap());
        assert_eq!((next().tried_at, next().attempts), (first, 2));
    }

    /// Another account: nothing of the pairing or the choices stays.
    #[test]
    fn test_another_account_begins_anew() {
        let (store, _tmp) = test_store();
        let mut other = paired(&store, "here");
        other.workspace = "w2".into();
        (other.person, other.dm) = (None, String::new());
        let row = store.channel_claim(&owner(), &other).unwrap();
        assert!(row.person.is_none() && !row.sends());
    }

    fn there(place: &str, message: &str, thread: &str, agent: Option<&str>) -> ChannelAsk {
        ChannelAsk {
            channel: "chat".into(),
            place: place.into(),
            message: message.into(),
            thread: thread.into(),
            state: "open".into(),
            agent: agent.map(String::from),
            ..Default::default()
        }
    }

    fn anyone(_: &str) -> bool {
        true
    }

    /// A message is taken once, and only while it is asked there.
    #[test]
    fn test_a_message_is_taken_as_a_question_once() {
        let (store, _tmp) = test_store();
        let takes = |seen: &MessagingChannel, place: &str, message: &str, thread: &str| {
            let row = there(place, message, thread, None);
            store.channel_ask_take(seen, &row, &anyone).unwrap()
        };
        let off = paired(&store, "here");
        assert!(!takes(&off, "dm", "1", "1"));
        let on = change(&store, "here", false, None, |c| {
            c.ask_since = Some(now_utc())
        });
        assert!(!takes(&on, "elsewhere", "1", "1"));
        assert!(takes(&on, "dm", "1", "1"));
        assert!(!takes(&on, "dm", "1", "1"));
        assert!(takes(&on, "dm", "2", "1"));
        let open = store.channel_asks_open("chat").unwrap();
        assert_eq!(open.len(), 2);
        let mut first = open[0].clone();
        (first.state, first.ask) = ("done".into(), Some("ask_1".into()));
        store.channel_ask_note(&first).unwrap();
        assert_eq!(store.channel_asks_open("chat").unwrap().len(), 1);
        assert_eq!(store.channel_asks_in("chat", "dm", "1").unwrap().len(), 2);
        // off and on again, it isn't the one that was seen
        change(&store, "here", false, None, |c| c.ask_since = None);
        assert!(!takes(&on, "dm", "3", "3"));
        // whoever is paired next carries nothing on
        change(&store, "here", true, None, |c| c.unpair());
        assert!(store.channel_asks_in("chat", "dm", "1").unwrap().is_empty());
    }

    /// A channel that answers, with a place of Scout's own.
    fn scouts(store: &Store) -> MessagingChannel {
        paired(store, "here");
        change(store, "here", false, None, |c| {
            c.ask_since = Some(now_utc());
            let (id, name) = ("room".into(), "scout".into());
            c.places
                .insert("ag_scout".into(), ChannelPlace { id, name });
        })
    }

    /// Whose place it is: one agent's that is there, and never the direct
    /// messages or the place all of them write to.
    #[test]
    fn test_a_place_is_one_agents_own() {
        let (store, _tmp) = test_store();
        let mut c = scouts(&store);
        assert_eq!(c.agent_at("room", &anyone), Some("ag_scout"));
        assert_eq!(c.agent_at("dm", &anyone), None);
        assert_eq!(c.agent_at("room", &|a| a != "ag_scout"), None);
        // one that is gone left its choice behind; one that is there shares it
        let room = c.places["ag_scout"].clone();
        c.places.insert("ag_other".into(), room.clone());
        assert_eq!(c.agent_at("room", &|a| a == "ag_other"), Some("ag_other"));
        assert_eq!(c.agent_at("room", &anyone), None);
        c.places.remove("ag_other");
        c.place = room;
        assert_eq!(c.agent_at("room", &anyone), None);
        // what was written there for it isn't taken for anyone else
        let seen = store.channel("chat").unwrap().unwrap();
        for (agent, taken) in [
            (None, false),
            (Some("ag_other"), false),
            (Some("ag_scout"), true),
        ] {
            let row = there("room", "1", "1", agent);
            let got = store.channel_ask_take(&seen, &row, &anyone).unwrap();
            assert_eq!(got, taken, "{agent:?}");
        }
        let held = store.channel_asks_in("chat", "room", "1").unwrap();
        assert_eq!(held[0].agent.as_deref(), Some("ag_scout"));
    }

    struct Said<'a> {
        store: &'a Store,
        seen: MessagingChannel,
    }

    impl Said<'_> {
        /// The owner writes this message, and it is done with.
        fn says(&self, message: &str, thread: &str, tells: Tells) -> Option<(AskTold, Guidance)> {
            let mut row = there("room", message, thread, Some("ag_scout"));
            assert!((self.store)
                .channel_ask_take(&self.seen, &row, &anyone)
                .unwrap());
            let tell = |row: &ChannelAsk| {
                (self.store)
                    .channel_ask_tells(&owner(), &self.seen, row, &anyone, tells)
                    .unwrap()
            };
            let done = tell(&row);
            let held = self.store.channel_asks_in("chat", "room", thread).unwrap();
            let held = held.into_iter().find(|r| r.message == message).unwrap();
            assert_eq!(held.told, done.as_ref().map(|(told, _)| told.clone()));
            (row.state, row.told) = ("done".into(), held.told);
            self.store.channel_ask_note(&row).unwrap();
            // and then no more
            assert_eq!(tell(&row), None);
            done
        }

        /// Why this message of the owner's changes nothing.
        fn refuses(&self, message: &str, thread: &str, tells: Tells) -> String {
            let row = there("room", message, thread, Some("ag_scout"));
            let store = self.store;
            assert!(store.channel_ask_take(&self.seen, &row, &anyone).unwrap());
            let why = store.channel_ask_tells(&owner(), &self.seen, &row, &anyone, tells);
            let noted = store.channel_asks_in("chat", "room", thread).unwrap();
            assert_eq!(
                noted.iter().find(|r| r.message == message).unwrap().told,
                None
            );
            why.unwrap_err().to_string()
        }

        /// What was offered with this message.
        fn offers(&self, message: &str, thread: &str, offer: AskTold) {
            let mut row = there("room", message, thread, Some("ag_scout"));
            assert!((self.store)
                .channel_ask_take(&self.seen, &row, &anyone)
                .unwrap());
            (row.state, row.told) = ("done".into(), Some(offer));
            self.store.channel_ask_note(&row).unwrap();
        }

        fn goes_by(&self) -> Vec<String> {
            let held = self.store.agent_guidance("ag_scout").unwrap();
            held.into_iter().map(|g| g.words).collect()
        }
    }

    const THEN: &str = "2026-05-01T08:00:00Z";

    /// What is said in its own place is kept with where and when it was said,
    /// and `undo` takes back the newest thing in this thread, or puts it back.
    #[test]
    fn test_what_is_said_in_its_place_is_kept_and_undone() {
        let (store, _tmp) = test_store();
        let seen = scouts(&store);
        let s = Said {
            store: &store,
            seen,
        };
        assert_eq!(s.says("1", "0", Tells::Undo), None);
        let (told, kept) = s.says("2", "0", Tells::Words("Be brief.", THEN)).unwrap();
        assert_eq!(told, AskTold::Kept(kept.id.clone()));
        assert_eq!(
            (
                kept.via.as_str(),
                kept.place.as_str(),
                kept.created_at.as_str()
            ),
            ("chat", "room", THEN)
        );
        let (known, _) = s.says("3", "0", Tells::Words("be brief", THEN)).unwrap();
        assert_eq!(known, AskTold::Known(kept.id.clone()));
        let (_, metres) = (s.says("4", "0", Tells::Words("Count in metres.", THEN))).unwrap();
        assert_eq!(s.goes_by(), ["Count in metres.", "Be brief."]);
        // another thread's are its own
        assert_eq!(s.says("6", "5", Tells::Undo), None);
        let id = metres.id;
        for (message, told, live) in [
            ("7", AskTold::Unkept(id.clone()), false),
            ("8", AskTold::Unforgot(id.clone()), true),
            ("9", AskTold::Unkept(id), false),
        ] {
            let (did, undone) = s.says(message, "0", Tells::Undo).unwrap();
            assert_eq!((did, undone.live), (told, live));
            assert!(s.goes_by().contains(&"Be brief.".to_string()));
        }
        // a limit is said, and nothing is kept or noted
        let long = Tells::Words(&"x".repeat(601), THEN);
        let why = s.refuses("10", "0", long);
        assert!(why.contains("the most at once"), "{why}");
    }

    /// WHERE THE NEWEST THING CAN'T BE UNDONE, NOTHING IS: not the one before
    /// it, which the owner isn't thinking of.
    #[test]
    fn test_undo_never_reaches_past_the_newest_thing() {
        let (store, _tmp) = test_store();
        let seen = scouts(&store);
        let s = Said {
            store: &store,
            seen,
        };
        let signs = Tells::Words("Sign with A.H.", THEN);
        let (_, kept) = s.says("1", "0", signs).unwrap();
        let asked = "only asked";
        s.offers("2", "0", AskTold::Keep("Be brief.".into()));
        assert!(s.refuses("3", "0", Tells::Undo).contains(asked));
        s.offers("4", "0", AskTold::Forget(kept.id.clone()));
        assert!(s.refuses("5", "0", Tells::Undo).contains(asked));
        s.says("6", "0", signs);
        let why = s.refuses("7", "0", Tells::Undo);
        assert!(why.contains("nothing to undo"), "{why}");
        // beside the threads it is about the newest in any
        assert!(s.refuses("8", "8", Tells::Undo).contains("nothing to undo"));
        let (_, metres) = (s.says("9", "0", Tells::Words("Count in metres.", THEN))).unwrap();
        store.agent_guidance_remove(&owner(), &metres.id).unwrap();
        let why = s.refuses("10", "0", Tells::Undo);
        assert!(why.contains("something else was done"), "{why}");
        assert_eq!(s.goes_by(), ["Sign with A.H."]);
    }

    /// `keep` and `forget` say yes to what was offered last, and only that.
    #[test]
    fn test_yes_is_to_what_was_offered_last() {
        let (store, _tmp) = test_store();
        let seen = scouts(&store);
        let s = Said {
            store: &store,
            seen,
        };
        assert_eq!(s.says("1", "0", Tells::Keep(THEN)), None);
        s.offers("2", "0", AskTold::Keep("Be brief.".into()));
        assert_eq!(s.says("3", "0", Tells::Forget), None);
        let (told, kept) = s.says("4", "0", Tells::Keep(THEN)).unwrap();
        assert_eq!(told, AskTold::Kept(kept.id.clone()));
        assert_eq!(s.says("5", "0", Tells::Keep(THEN)), None);

        s.offers("6", "0", AskTold::Forget(kept.id.clone()));
        assert_eq!(s.says("7", "0", Tells::Keep(THEN)), None);
        let (told, _) = s.says("8", "0", Tells::Forget).unwrap();
        assert_eq!(told, AskTold::Forgot(kept.id.clone()));
        assert!(s.goes_by().is_empty());
        let (told, _) = s.says("9", "0", Tells::Undo).unwrap();
        assert_eq!(told, AskTold::Unforgot(kept.id.clone()));
        assert_eq!(s.goes_by(), ["Be brief."]);
        // and that undone, it is gone again
        let (told, _) = s.says("10", "0", Tells::Undo).unwrap();
        assert_eq!(told, AskTold::Unkept(kept.id));

        // not in a thread, it is about the last one in any
        s.offers("12", "11", AskTold::Keep("Cite a source.".into()));
        assert!(s.says("13", "13", Tells::Keep(THEN)).is_some());
        assert!(s.says("14", "14", Tells::Undo).is_some());
        // one of another agent's isn't its to take back
        let other = NewGuidance {
            agent: "ag_other".into(),
            words: "Be loud.".into(),
            ..Default::default()
        };
        let other = store.agent_guidance_add(&owner(), &other).unwrap();
        s.offers("15", "0", AskTold::Forget(other.row().id.clone()));
        assert_eq!(s.says("16", "0", Tells::Forget), None);
        assert!(store.agent_guidance("ag_other").unwrap()[0].live);
    }

    /// Nothing is changed, and no job made, once the channel isn't what it
    /// was: switched off, someone else's, or the place another agent's.
    #[test]
    fn test_a_place_that_changed_hands_keeps_nothing() {
        let (store, _tmp) = test_store();
        let seen = scouts(&store);
        let row = there("room", "1", "1", Some("ag_scout"));
        assert!(store.channel_ask_take(&seen, &row, &anyone).unwrap());
        let words = Tells::Words("Be brief.", THEN);
        let tell = |runs: &dyn Fn(&str) -> bool| {
            let told = (store.channel_ask_tells(&owner(), &seen, &row, runs, words)).unwrap();
            let before = store.agent_tasks(50, true).unwrap().len();
            let job = NewAgentTask {
                agent_id: Some("ag_scout"),
                request: "count the boats",
                brief: "Count the boats.",
                ..Default::default()
            };
            let made = (store.channel_ask_job(&owner(), &seen, &row, runs, &job)).unwrap();
            assert_eq!(made.is_some(), told.is_some());
            let after = store.agent_tasks(50, true).unwrap().len();
            assert_eq!(after - before, usize::from(told.is_some()));
            if let Some(made) = made {
                assert_eq!(made.status, "proposed");
                assert_eq!(made.agent_id.as_deref(), Some("ag_scout"));
                // and never another's than the one whose place it is
                for agent_id in [Some("ag_other"), None] {
                    let job = NewAgentTask {
                        agent_id,
                        ..job.clone()
                    };
                    let none = store.channel_ask_job(&owner(), &seen, &row, runs, &job);
                    assert!(none.unwrap().is_none());
                }
            }
            told
        };
        assert_eq!(tell(&|_| false), None);
        change(&store, "here", false, None, |c| {
            let room = c.places.remove("ag_scout").unwrap();
            c.places.insert("ag_other".into(), room);
        });
        assert_eq!(tell(&anyone), None);
        let back = |c: &mut MessagingChannel| {
            let room = c.places.remove("ag_other").unwrap();
            c.places.insert("ag_scout".into(), room);
        };
        change(&store, "here", false, None, back);
        change(&store, "here", false, None, |c| c.paused = true);
        assert_eq!(tell(&anyone), None);
        change(&store, "here", false, None, |c| c.paused = false);
        assert!(tell(&anyone).is_some());
        // a place of no agent's own changes nothing of any
        let dm = there("dm", "1", "1", None);
        assert!(store.channel_ask_take(&seen, &dm, &anyone).unwrap());
        let told = store.channel_ask_tells(&owner(), &seen, &dm, &anyone, words);
        assert_eq!(told.unwrap(), None);
    }

    /// A job asked for in a thread belongs to it: its lines go there from the
    /// first, until that thread is gone.
    #[test]
    fn test_a_job_belongs_to_the_thread_it_was_asked_for_in() {
        let (store, _tmp) = test_store();
        let seen = scouts(&store);
        let asker = Actor::new("agent:channel:chat");
        let ask = store.ask_start(&asker, "count the boats", None).unwrap();
        let mut row = there("room", "7", "5", Some("ag_scout"));
        assert!(store.channel_ask_take(&seen, &row, &anyone).unwrap());
        row.ask = Some(ask.clone());
        store.channel_ask_note(&row).unwrap();
        let job = |ask: Option<&str>| {
            let agent = Some("ag_scout");
            let made =
                store.create_agent_task(&owner(), ask, agent, "count", "count", &[], None, false);
            made.unwrap().id
        };
        let (its, other) = (job(Some(&ask)), job(None));
        let root = |place: &str, job: &str| store.outbox_root("chat", place, job).unwrap();
        assert_eq!(root("room", &its).as_deref(), Some("5"));
        assert_eq!(root("room", &other), None);
        assert_eq!(root("dm", &its), None);
        let about = |root: &str| store.outbox_about("chat", "room", root).unwrap();
        assert_eq!(about("5"), (vec![its.clone()], vec![]));
        assert_eq!(about("7"), (vec![], vec![]));
        store.outbox_root_gone("chat", "room", &its).unwrap();
        assert_eq!(root("room", &its), None);
        assert_eq!(about("5"), (vec![], vec![]));
    }

    /// The channel's own conversations go after their days; one the owner
    /// carried on stays, and so does everyone else's.
    #[test]
    fn test_old_questions_are_forgotten_and_the_owners_stay() {
        let (store, _tmp) = test_store();
        let (there, me) = (Actor::new("agent:channel:chat"), owner());
        let ask = |who: &Actor, thread: Option<&str>| store.ask_start(who, "how?", thread).unwrap();
        let (only, both, mine) = (ask(&there, None), ask(&there, None), ask(&me, None));
        ask(&there, Some(&only));
        ask(&me, Some(&both));
        let old = at_offset(-8 * 24 * 3600);
        let forget = || store.channel_asks_forget("chat", &there.actor, 7).unwrap();
        assert_eq!(forget(), 0);
        store
            .lock()
            .execute("UPDATE ask_log SET ts = ?1", [&old])
            .unwrap();
        let fresh = ask(&there, None);
        assert_eq!(forget(), 2);
        let held = |id: &str| store.ask_get(id).unwrap().is_some();
        assert!(!held(&only) && held(&both) && held(&mine) && held(&fresh));
    }

    /// The switch goes with the channel, off until it is turned on; an older
    /// node's copy, which doesn't know it, never turns it off.
    #[test]
    fn test_an_older_nodes_copy_changes_no_switch() {
        let (store, _tmp) = test_store();
        assert!(!paired(&store, "here").answers());
        let on = change(&store, "here", false, None, |c| {
            c.ask_since = Some(now_utc());
            c.sees.insert("notes".into(), "on".into());
        });
        assert!(on.answers() && on.sees().on("notes") && !on.sees().on("tasks"));
        let mut page = store.channels_since("", 100).unwrap();
        let copy = page["channels"][0].as_object_mut().unwrap();
        copy.remove("ask_since");
        copy.remove("sees");
        assert_eq!(store.channels_apply(&page).unwrap(), 0);
        // upgraded since, it sends what it never knew as unset
        let copy = page["channels"][0].as_object_mut().unwrap();
        copy.insert("ask_since".into(), Value::Null);
        copy.insert("sees".into(), json!({}));
        assert_eq!(store.channels_apply(&page).unwrap(), 0);
        // and takes the host's copy, of the same stamp, in its place
        let (other, _tmp) = test_store();
        let whole = store.channels_since("", 100).unwrap();
        other.channels_apply(&page).unwrap();
        assert!(!other.channel("chat").unwrap().unwrap().answers());
        assert_eq!(other.channels_apply(&whole).unwrap(), 1);
        assert_eq!(other.channel("chat").unwrap().unwrap(), on);
        assert_eq!(store.channel("chat").unwrap().unwrap(), on);
        // claimed elsewhere, only what is asked from then on counts
        let mut claim = on.clone();
        claim.host = "there".into();
        claim.claimed_at = now_utc();
        wait_a_second();
        let claimed = store.channel_claim(&owner(), &claim).unwrap();
        assert!(claimed.ask_since > on.ask_since, "{claimed:?}");
    }

    /// Refused tokens stay the problem while other things go well or wrong,
    /// until tokens pass their check.
    #[test]
    fn test_refused_tokens_stay_the_problem_until_they_are_good() {
        let (store, _tmp) = test_store();
        paired(&store, "here");
        let why = || {
            let c = store.channel("chat").unwrap().unwrap();
            c.problem.map(|p| (p.why, p.tokens))
        };
        let refused = Some(("refused".to_string(), true));
        let say = |why: &str, place: Option<&str>, tokens: bool| {
            store
                .channel_problem("chat", "here", why, place, tokens)
                .unwrap()
        };
        say("away", None, false);
        assert!(say("refused", Some("dm"), true));
        assert!(!store.channel_works("chat", "here", "dm").unwrap());
        assert!(!say("away", None, false));
        assert_eq!(why(), refused);
        assert!(store.channel_tokens_good("chat", "here").unwrap());
        assert_eq!(why(), None);
        say("away", None, false);
        assert!(!store.channel_tokens_good("chat", "here").unwrap());
        assert!(store.channel_works("chat", "here", "dm").unwrap());
    }
}
