//! MESSAGING CHANNELS: what agents tell the owner (`agents/agent_log.rs`),
//! sent where the owner reads messages. Core `store/channels.rs` keeps the
//! channels and what became of each line; `deliver.rs` sends.
//!
//! NOTHING IN HERE NAMES A PROVIDER but the list in `adapters()`. A provider
//! is an [`Adapter`]: it says who the tokens are, who can read a place, and
//! sends one message. What is said, to whom, when, and whether at all is
//! decided here, the same for every one.
//!
//! - THE LOG COMES FIRST. A channel only ever sends lines of the log, and
//!   says of each what became of it.
//! - ONE PERSON, bound by pairing: a short-lived code, used once, which the
//!   signed-in owner sends to the bot. The provider's ids are what is kept;
//!   a name proves nothing.
//! - ONLY WHERE NO ONE ELSE READS: a place must hold the owner and the bot
//!   and nobody else, asked again before sending (`AUDIENCE_FOR`).
//! - ONE NODE, the host, holds the tokens, sealed in its own files
//!   (`<home>/channels/<id>.sealed`), and is the only one that connects.
//!   They are never shown, logged, synced, exported or part of an error.
//! - THE OWNER CAN ASK THERE (`ask.rs`), once they turn it on: read only, and
//!   no more than the channel is cleared for.
//! - Every change needs the owner, and the vault open when it lets more out;
//!   stopping (pause, unpair, disconnect, no more answers) only the owner.

mod ask;
mod deliver;
#[cfg(test)]
mod fake_slack;
#[cfg(test)]
mod mock;
pub mod routes;
mod slack;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use hearthloom_core::store::{
    kinds_seen, Actor, AgentRow, ChannelPlace, ChannelSenders, Clearance, MemoryLevel,
    MessagingChannel, OutboxRow, QuietHours, Sees, CHANNEL_WAIT_HOURS,
};
use serde_json::{json, Value};
use tokio::sync::{mpsc, Notify};

use crate::agents::agent_log;
use crate::AppState;

/// Send what agents tell the owner, and answer what the owner asks there.
pub async fn run_loop(state: AppState) {
    tokio::join!(deliver::run_loop(state.clone()), ask::run_loop(state));
}

/* ————— what a provider is ————— */

pub type Boxed<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// One token the owner gives.
#[derive(Debug, Clone, Copy)]
pub struct TokenField {
    pub id: &'static str,
    pub label: &'static str,
    /// How each begins: which is which, and a wrong one is told at once.
    pub starts: &'static str,
    /// Where the owner finds it.
    pub whence: &'static str,
}

/// A channel's tokens. They print as nothing. With them, which entering of
/// them it was on this node: the same ones entered again are others.
#[derive(Clone, Default, PartialEq)]
pub struct Tokens(BTreeMap<String, String>, u64);

impl std::fmt::Debug for Tokens {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Tokens(hidden)")
    }
}

impl Tokens {
    pub fn get(&self, id: &str) -> &str {
        self.0.get(id).map_or("", String::as_str)
    }

    /// What the owner entered, checked. No error quotes any of it.
    fn check(fields: &[TokenField], given: &Value) -> Result<Self> {
        let mut out = BTreeMap::new();
        for f in fields {
            let value = given[f.id].as_str().unwrap_or("").trim();
            if value.is_empty() {
                bail!("the {} is missing ({})", f.label.to_lowercase(), f.whence);
            }
            let plain = value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b));
            if !value.starts_with(f.starts) || value.len() < f.starts.len() + 8 || !plain {
                bail!(
                    "that isn't a {}: it begins with {} ({})",
                    f.label.to_lowercase(),
                    f.starts,
                    f.whence
                );
            }
            if value.len() > 500 {
                bail!("the {} is too long", f.label.to_lowercase());
            }
            out.insert(f.id.to_string(), value.to_string());
        }
        Ok(Tokens(out, 0))
    }
}

/// Whose tokens these are.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Account {
    pub workspace: String,
    pub workspace_name: String,
    /// Who the bot is there.
    pub bot: String,
}

/// Where a message can go.
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub id: String,
    pub name: String,
}

/// Who reads a place.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Audience {
    pub name: String,
    /// Closed to anyone not in it, and to other workspaces.
    pub private: bool,
    /// Everyone in it; the bot may be left out.
    pub people: Vec<String>,
}

/// What someone wrote where the bot reads: to it directly, or in a private
/// place it was added to. An adapter hands over what a person wrote and sent
/// themselves, once: no edit, no deletion, no notice, nothing of a bot's.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Incoming {
    pub workspace: String,
    pub person: String,
    pub place: String,
    /// The message in its place: the same however often it is delivered.
    pub id: String,
    /// The first message of the thread it is in, if it is in one.
    pub root: Option<String>,
    /// When it was written (Unix time), by the provider's clock.
    pub at: i64,
    /// To the bot directly.
    pub direct: bool,
    /// Their own words, without what they struck out and the bot's name.
    pub text: String,
    /// Someone or some place is named in them by a mention, of which only
    /// `@someone` is left here.
    pub mentions: bool,
    /// What is there of others: quoted, forwarded, a link's preview.
    pub shared: Vec<String>,
    /// How many files came with it. They aren't read.
    pub files: usize,
}

/// One message. `title`, `note`, `link` and `without_link` are Hearthloom's
/// words; `about` and `text` can be an agent's or a model's, and a note can
/// repeat some, so an adapter sends these as plain text: no link, mention or
/// style may come of them, and a long one is cut to what the provider advises.
/// No title: it begins with its text.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Message {
    /// The same at every attempt: `Adapter::find` looks for it.
    pub key: String,
    pub title: String,
    pub about: Option<String>,
    pub text: Option<String>,
    /// What Hearthloom adds, set apart from the text.
    pub note: Option<String>,
    /// (address, what it says)
    pub link: Option<(String, String)>,
    /// What stands there when this node has no address to link to.
    pub without_link: String,
    /// Shown in the place itself too, not only in its thread.
    pub loud: bool,
}

/// It arrived: the first message of its thread (itself, when it began one).
#[derive(Debug, Clone, PartialEq)]
pub struct Receipt {
    pub root: String,
    /// The message itself (`Adapter::change`).
    pub id: String,
}

/// Why a call to the provider gave nothing, in words the owner may read.
#[derive(Debug, Clone, PartialEq)]
pub enum Fault {
    /// Asked to wait this long. Nothing arrived.
    Busy(Duration),
    /// It couldn't be reached. Nothing arrived.
    Down(String),
    /// No telling whether it arrived.
    Unknown(String),
    /// This message can't be sent.
    Message(String),
    /// The thread it was for is gone.
    Thread,
    /// The place can't be sent to.
    Place(String),
    /// The tokens are refused, or may not do this.
    Account(String),
}

impl Fault {
    pub fn why(&self) -> String {
        match self {
            Fault::Busy(time) => format!("asked to wait {} s", time.as_secs()),
            Fault::Thread => "its thread is gone".into(),
            Fault::Down(why)
            | Fault::Unknown(why)
            | Fault::Message(why)
            | Fault::Place(why)
            | Fault::Account(why) => why.clone(),
        }
    }
}

/// A messaging provider.
pub trait Adapter: Send + Sync {
    fn id(&self) -> &'static str;
    fn name(&self) -> &'static str;
    fn tokens(&self) -> &'static [TokenField];
    /// How it is set up, for the page and the shell: `link`, `link_label`,
    /// `steps`, `warning`, `pair`, `place`.
    fn setup(&self) -> Value;
    fn check<'a>(&'a self, tokens: &'a Tokens) -> Boxed<'a, Result<Account, Fault>>;
    /// Hand over what people write where the bot reads, until dropped.
    /// Returns only when it can't go on, or has been out of reach for about a
    /// minute: the caller says so, and asks again.
    fn listen<'a>(&'a self, tokens: &'a Tokens, heard: mpsc::Sender<Incoming>) -> Boxed<'a, Fault>;
    fn audience<'a>(
        &'a self,
        tokens: &'a Tokens,
        place: &'a str,
    ) -> Boxed<'a, Result<Audience, Fault>>;
    /// The private places the bot was added to.
    fn places<'a>(&'a self, tokens: &'a Tokens) -> Boxed<'a, Result<Vec<Place>, Fault>>;
    fn send<'a>(
        &'a self,
        tokens: &'a Tokens,
        place: &'a str,
        root: Option<&'a str>,
        message: &'a Message,
    ) -> Boxed<'a, Result<Receipt, Fault>>;
    /// Put this in place of a message the bot sent. Done twice, it is done
    /// once.
    fn change<'a>(
        &'a self,
        tokens: &'a Tokens,
        place: &'a str,
        id: &'a str,
        message: &'a Message,
    ) -> Boxed<'a, Result<(), Fault>>;
    /// Take away a message the bot sent. `Fault::Thread`: it is gone already.
    fn remove<'a>(
        &'a self,
        tokens: &'a Tokens,
        place: &'a str,
        id: &'a str,
    ) -> Boxed<'a, Result<(), Fault>>;
    /// The message with this key, if it is there already. `since`: Unix time.
    fn find<'a>(
        &'a self,
        tokens: &'a Tokens,
        place: &'a str,
        root: Option<&'a str>,
        key: &'a str,
        since: i64,
    ) -> Boxed<'a, Result<Option<Receipt>, Fault>>;
}

/// EVERY PROVIDER there is.
fn adapters() -> Vec<Arc<dyn Adapter>> {
    vec![Arc::new(slack::Slack::new(
        std::env::var("HEARTHLOOM_SLACK_API_URL").ok().as_deref(),
    ))]
}

/* ————— what this node holds in memory ————— */

/// How long a pairing code lasts, and how many wrong ones end it.
const CODE_FOR: Duration = Duration::from_secs(10 * 60);
const WRONG_CODES: usize = 20;
/// How long a place found to be the owner's alone counts as that.
const AUDIENCE_FOR: Duration = Duration::from_secs(120);
/// Between two messages: providers take about one a second for each place.
const PACE: Duration = Duration::from_millis(1100);

/// Between tries of tokens that were refused.
const CHECK_AGAIN: Duration = Duration::from_secs(300);

struct Pairing {
    /// Which one: a listener ends only its own.
    turn: u64,
    until: Instant,
    expires_at: String,
    /// listening | expired | failed
    state: &'static str,
    why: Option<String>,
    task: Option<tokio::task::AbortHandle>,
}

impl Drop for Pairing {
    fn drop(&mut self) {
        if let Some(task) = &self.task {
            task.abort();
        }
    }
}

pub(crate) struct Runtime {
    adapters: Vec<Arc<dyn Adapter>>,
    pace: Duration,
    tokens: Mutex<HashMap<String, Tokens>>,
    pairing: Mutex<HashMap<String, Pairing>>,
    /// Places the owner alone reads, and when that was seen.
    audience: Mutex<HashMap<(String, String), Instant>>,
    /// Channels nothing is sent to until then.
    hold: Mutex<HashMap<String, Instant>>,
    /// Places of one, the rest of it going on.
    apart: Mutex<HashMap<(String, String), Instant>>,
    /// Held while this node's tokens and what the channel says of its host
    /// are changed, or compared: a clean-up in between would delete the
    /// tokens just entered.
    turn: Mutex<()>,
    wake: Notify,
    /// How often tokens were entered or opened here (`Tokens`).
    entered: std::sync::atomic::AtomicU64,
    /* what the owner asks (`ask.rs`) */
    receivers: Mutex<HashMap<String, ask::Receiver>>,
    /// The questions this run is at, (channel, place, message), and whether
    /// each counts among those answered at once.
    going: Mutex<HashMap<(String, String, String), bool>>,
    /// One at a time in each channel.
    lines: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// Until when what is left to end waits, in a place or (none) anywhere.
    put_off: Mutex<HashMap<(String, String), Instant>>,
    limits: Mutex<ask::Limits>,
    wake_asks: Notify,
    /// When refused tokens were last tried again.
    checked: Mutex<HashMap<String, Instant>>,
}

impl Runtime {
    fn new(adapters: Vec<Arc<dyn Adapter>>, pace: Duration) -> Self {
        Runtime {
            adapters,
            pace,
            tokens: Default::default(),
            pairing: Default::default(),
            audience: Default::default(),
            hold: Default::default(),
            apart: Default::default(),
            turn: Default::default(),
            wake: Notify::new(),
            entered: Default::default(),
            receivers: Default::default(),
            going: Default::default(),
            lines: Default::default(),
            put_off: Default::default(),
            limits: Default::default(),
            wake_asks: Notify::new(),
            checked: Default::default(),
        }
    }

    /// Were they, within `CHECK_AGAIN`? If not, they are now.
    fn checked_lately(&self, id: &str) -> bool {
        let mut all = self.checked.lock().unwrap();
        let lately = all.get(id).is_some_and(|t| t.elapsed() < CHECK_AGAIN);
        if !lately {
            all.insert(id.into(), Instant::now());
        }
        lately
    }

    fn line(&self, id: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut all = self.lines.lock().unwrap();
        all.entry(id.into()).or_default().clone()
    }

    /// Hold these tokens in memory (`all`: `self.tokens`), as entered now.
    fn keep(
        &self,
        all: &mut HashMap<String, Tokens>,
        id: &str,
        held: BTreeMap<String, String>,
    ) -> Tokens {
        let n = self
            .entered
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tokens = Tokens(held, n + 1);
        all.insert(id.into(), tokens.clone());
        tokens
    }

    fn adapter(&self, id: &str) -> Result<Arc<dyn Adapter>> {
        self.adapters
            .iter()
            .find(|a| a.id() == id)
            .cloned()
            .ok_or_else(|| {
                let known: Vec<_> = self.adapters.iter().map(|a| a.id()).collect();
                anyhow!("there is no channel {id:?} here: {}", known.join(", "))
            })
    }

    /// Something changed: look again, now.
    fn poke(&self, id: &str) {
        self.hold.lock().unwrap().remove(id);
        self.checked.lock().unwrap().remove(id);
        self.apart.lock().unwrap().retain(|(c, _), _| c != id);
        self.audience.lock().unwrap().retain(|(c, _), _| c != id);
        self.put_off.lock().unwrap().retain(|(c, _), _| c != id);
        self.wake.notify_one();
        self.wake_asks.notify_one();
    }

    fn held(&self, id: &str) -> bool {
        self.hold
            .lock()
            .unwrap()
            .get(id)
            .is_some_and(|until| *until > Instant::now())
    }

    fn hold(&self, id: &str, time: Duration) {
        self.hold
            .lock()
            .unwrap()
            .insert(id.into(), Instant::now() + time);
    }

    /// One place waits; what goes elsewhere doesn't.
    fn hold_place(&self, id: &str, place: &str, time: Duration) {
        let until = Instant::now() + time;
        let mut all = self.apart.lock().unwrap();
        all.insert((id.into(), place.into()), until);
    }

    fn put_off(&self, id: &str, place: &str, time: Duration) {
        let until = Instant::now() + time;
        let mut all = self.put_off.lock().unwrap();
        all.insert((id.into(), place.into()), until);
    }

    fn is_put_off(&self, id: &str, place: &str) -> bool {
        let mut all = self.put_off.lock().unwrap();
        all.retain(|_, until| *until > Instant::now());
        ["", place]
            .iter()
            .any(|p| all.contains_key(&(id.to_string(), p.to_string())))
    }

    fn held_places(&self, id: &str) -> HashSet<String> {
        let mut all = self.apart.lock().unwrap();
        all.retain(|_, until| *until > Instant::now());
        all.keys()
            .filter(|(c, _)| c == id)
            .map(|(_, place)| place.clone())
            .collect()
    }
}

type Runtimes = Mutex<HashMap<PathBuf, Arc<Runtime>>>;

fn runtimes() -> &'static Runtimes {
    static ALL: OnceLock<Runtimes> = OnceLock::new();
    ALL.get_or_init(Default::default)
}

/// This node's: one per data home.
pub(crate) fn runtime(state: &AppState) -> Arc<Runtime> {
    runtimes()
        .lock()
        .unwrap()
        .entry(state.home.root().to_path_buf())
        .or_insert_with(|| Arc::new(Runtime::new(adapters(), PACE)))
        .clone()
}

#[cfg(test)]
fn set_runtime(state: &AppState, adapters: Vec<Arc<dyn Adapter>>) -> Arc<Runtime> {
    let rt = Arc::new(Runtime::new(adapters, Duration::ZERO));
    runtimes()
        .lock()
        .unwrap()
        .insert(state.home.root().to_path_buf(), rt.clone());
    rt
}

/* ————— the tokens ————— */

fn sealed_path(state: &AppState, id: &str) -> PathBuf {
    state
        .home
        .root()
        .join("channels")
        .join(format!("{id}.sealed"))
}

fn save_tokens(state: &AppState, id: &str, tokens: &Tokens) -> Result<()> {
    use std::io::Write;
    let sealed = hearthloom_core::secrets::seal_node(
        state.home.root(),
        json!(tokens.0).to_string().as_bytes(),
    )
    .context("the tokens couldn't be sealed")?;
    let path = sealed_path(state, id);
    let dir = path.parent().ok_or_else(|| anyhow!("no folder"))?;
    std::fs::create_dir_all(dir)?;
    // readable by this account only (as it is made), and never half written
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(&sealed)?;
    file.as_file().sync_all()?;
    let rt = runtime(state);
    let mut held = rt.tokens.lock().unwrap();
    file.persist(&path)?;
    rt.keep(&mut held, id, tokens.0.clone());
    Ok(())
}

/// This node's tokens for a channel; None when it has none it can open. The
/// file and what is held of it are read and changed under one lock, here, in
/// `save_tokens` and in `forget_tokens`: one loader, and nothing it read
/// comes back after the tokens were replaced or deleted.
fn tokens_of(state: &AppState, id: &str) -> Option<Tokens> {
    let rt = runtime(state);
    let mut held = rt.tokens.lock().unwrap();
    if let Some(tokens) = held.get(id) {
        return Some(tokens.clone());
    }
    let sealed = std::fs::read(sealed_path(state, id)).ok()?;
    let open = hearthloom_core::secrets::unseal_node(state.home.root(), &sealed).ok()?;
    Some(rt.keep(&mut held, id, serde_json::from_slice(&open).ok()?))
}

/// Forget the tokens of a channel this node doesn't send for (any more): in
/// memory, on disk, and whatever listens with them.
fn forget_tokens(state: &AppState, id: &str) -> Result<()> {
    let rt = runtime(state);
    let _turn = rt.turn.lock().unwrap();
    // as it is now: it may have been connected here since the caller looked
    let me = here(state);
    if (state.store.channel(id)?).is_some_and(|c| c.host == me && !c.closed) {
        return Ok(());
    }
    rt.pairing.lock().unwrap().remove(id);
    rt.poke(id);
    let mut held = rt.tokens.lock().unwrap();
    held.remove(id);
    match std::fs::remove_file(sealed_path(state, id)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(e).context("the sealed tokens couldn't be deleted")
        }
        _ => Ok(()),
    }
}

/* ————— the owner's changes ————— */

fn owner() -> Actor {
    Actor::new("human:dashboard")
}

fn here(state: &AppState) -> String {
    crate::agents::node_id(state)
}

fn known(state: &AppState, id: &str) -> Result<(Arc<Runtime>, Arc<dyn Adapter>, MessagingChannel)> {
    let rt = runtime(state);
    let adapter = rt.adapter(id)?;
    let channel = state
        .store
        .channel(id)?
        .filter(|c| !c.closed)
        .ok_or_else(|| anyhow!("{} isn't connected", adapter.name()))?;
    if channel.host != here(state) {
        bail!(
            "{} is connected on {}: do this there",
            adapter.name(),
            channel.host_name
        );
    }
    Ok((rt, adapter, channel))
}

fn need_tokens(state: &AppState, name: &str, id: &str) -> Result<Tokens> {
    tokens_of(state, id)
        .ok_or_else(|| anyhow!("this node no longer has the tokens for {name}: enter them again"))
}

fn changed(state: &AppState, id: &str) {
    runtime(state).poke(id);
    // what may listen no more stops now, not at the next look
    if let Err(e) = ask::settle(state) {
        tracing::warn!("channel {id}: {e:#}");
    }
    crate::bus::touch(state, "operational.changed");
}

/// CONNECT IT HERE: the tokens are tried, then sealed on this node, which
/// from now on is the one that sends. Taking it over from another node has to
/// be said, since that one may be sending still. New tokens of the same app
/// change nothing else; those of another account or app start afresh, with
/// nobody paired. Answers which it was, when something was connected before.
pub async fn connect(
    state: &AppState,
    id: &str,
    given: &Value,
    take_over: bool,
) -> Result<Option<String>> {
    let rt = runtime(state);
    let adapter = rt.adapter(id)?;
    let tokens = Tokens::check(adapter.tokens(), given)?;
    let me = here(state);
    let held = state.store.channel(id)?.filter(|c| !c.closed);
    if let Some(other) = held.as_ref().filter(|c| c.host != me && !take_over) {
        bail!(
            "{} is connected on {}, and only one node may send. Disconnect it there first, or say \
             to take it over if that node is gone",
            adapter.name(),
            other.host_name
        );
    }
    let account = adapter
        .check(&tokens)
        .await
        .map_err(|fault| anyhow!("{}", fault.why()))?;
    let st = state.clone();
    let (id, name) = (id.to_string(), crate::agents::node_name(state));
    tokio::task::spawn_blocking(move || -> Result<Option<String>> {
        let _turn = rt.turn.lock().unwrap();
        let before = st.store.channel(&id)?.filter(|c| !c.closed);
        save_tokens(&st, &id, &tokens)?;
        rt.pairing.lock().unwrap().remove(&id);
        let now = hearthloom_core::time::now_utc();
        let new = st.store.channel_claim(
            &owner(),
            &MessagingChannel {
                id: id.clone(),
                provider: id.clone(),
                workspace: account.workspace,
                workspace_name: account.workspace_name,
                bot: account.bot,
                host: me,
                host_name: name,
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
            },
        )?;
        changed(&st, &id);
        Ok(before.map(|before| after_new_tokens(&before, &new)))
    })
    .await?
}

/// What new tokens left of what was connected before.
fn after_new_tokens(before: &MessagingChannel, new: &MessagingChannel) -> String {
    let now = &new.workspace_name;
    if before.workspace != new.workspace {
        format!(
            "These tokens are for another workspace: {now}, not {}. Nothing of the old pairing or \
             its settings is kept: pair it with you again.",
            before.workspace_name
        )
    } else if before.bot != new.bot {
        format!(
            "These tokens are for another app in {now}. Nothing of the old pairing or its \
             settings is kept: pair it with you again."
        )
    } else if new.person.is_none() {
        "Connected again. Now pair it with you.".into()
    } else {
        "Connected again. Your pairing, places and settings are as they were.".into()
    }
}

/// A call of the owner's own failed. Refused tokens are kept as the channel's
/// problem at once, so the page can offer new ones.
fn failed(state: &AppState, c: &MessagingChannel, tokens: &Tokens, fault: Fault) -> anyhow::Error {
    if matches!(fault, Fault::Account(_)) {
        if let Err(e) = deliver::tell(state, c, tokens, &fault, None) {
            tracing::warn!("channel {}: {e:#}", c.id);
        }
    }
    anyhow!("{}", fault.why())
}

/// Eight letters and digits none of which is taken for another.
fn new_code() -> String {
    const LETTERS: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";
    let mut code = String::new();
    while code.len() < 8 {
        // the bytes a v4 id leaves to chance, those past the last whole
        // round of the alphabet left out
        for (i, b) in uuid::Uuid::new_v4().as_bytes().iter().enumerate() {
            let whole = (256 / LETTERS.len()) * LETTERS.len();
            if i != 6 && i != 8 && (*b as usize) < whole && code.len() < 8 {
                code.push(LETTERS[*b as usize % LETTERS.len()] as char);
            }
        }
    }
    code
}

fn as_code(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .collect::<String>()
        .to_uppercase()
}

/// BEGIN PAIRING: a code for the owner to send to the bot. It counts for
/// `CODE_FOR`, once, and a new one ends the one before.
pub async fn pair(state: &AppState, id: &str) -> Result<Value> {
    let (rt, adapter, channel) = known(state, id)?;
    let tokens = need_tokens(state, adapter.name(), id)?;
    let code = new_code();
    let expires_at = (chrono::Utc::now() + chrono::Duration::from_std(CODE_FOR)?)
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let turn = uuid::Uuid::new_v4().as_u64_pair().0;
    let mut all = rt.pairing.lock().unwrap();
    // the one before stops listening as it is dropped
    all.insert(
        id.into(),
        Pairing {
            turn,
            until: Instant::now() + CODE_FOR,
            expires_at: expires_at.clone(),
            state: "listening",
            why: None,
            task: None,
        },
    );
    let listener = tokio::spawn(wait_for_code(
        state.clone(),
        adapter.clone(),
        tokens,
        channel,
        code.clone(),
        turn,
    ));
    if let Some(p) = all.get_mut(id) {
        p.task = Some(listener.abort_handle());
    }
    drop(all);
    // the code must come to this listener
    ask::settle(state)?;
    Ok(json!({
        "code": format!("{}-{}", &code[..4], &code[4..]),
        "expires_at": expires_at,
        "how": adapter.setup()["pair"],
    }))
}

/// How a listener ended, unless another took its place.
fn pairing_ended(rt: &Runtime, id: &str, turn: u64, state: &'static str, why: Option<String>) {
    let mut all = rt.pairing.lock().unwrap();
    if let Some(p) = all.get_mut(id).filter(|p| p.turn == turn) {
        // it is the listener itself that says so: nothing to abort
        p.task = None;
        (p.state, p.why) = (state, why);
        rt.wake_asks.notify_one();
    }
}

async fn wait_for_code(
    state: AppState,
    adapter: Arc<dyn Adapter>,
    tokens: Tokens,
    channel: MessagingChannel,
    code: String,
    turn: u64,
) {
    let rt = runtime(&state);
    let id = channel.id.clone();
    let (heard, mut messages) = mpsc::channel::<Incoming>(16);
    let listening = adapter.listen(&tokens, heard);
    tokio::pin!(listening);
    let deadline = tokio::time::sleep(CODE_FOR);
    tokio::pin!(deadline);
    let mut wrong = 0;
    let said = loop {
        tokio::select! {
            () = &mut deadline => return pairing_ended(&rt, &id, turn, "expired", None),
            fault = &mut listening => {
                let why = failed(&state, &channel, &tokens, fault).to_string();
                return pairing_ended(&rt, &id, turn, "failed", Some(why));
            }
            Some(m) = messages.recv() => {
                if !m.direct || m.workspace != channel.workspace || m.person == channel.bot {
                    continue;
                }
                // pasted as a block of code, it isn't among their own words
                if std::iter::once(&m.text).chain(&m.shared).any(|t| as_code(t) == code) {
                    break m;
                }
                // no answer: whoever wrote it may not be the owner
                wrong += 1;
                if wrong >= WRONG_CODES {
                    return pairing_ended(&rt, &id, turn, "failed",
                        Some("too many wrong codes were sent. Make a new one".into()));
                }
            }
        }
    };
    let paired = bind(&state, adapter.as_ref(), &tokens, &channel, &said).await;
    match paired {
        Ok(()) => {
            let message = Message {
                key: format!("hl_paired_{turn:x}"),
                title: "Paired. What your agents tell you will come here".into(),
                without_link: "Go back to Hearthloom to choose what this may show.".into(),
                ..Default::default()
            };
            // the answer to what the owner just wrote; if it is lost, the page says it
            let _ = adapter.send(&tokens, &said.place, None, &message).await;
            changed(&state, &id);
            let mut all = rt.pairing.lock().unwrap();
            if let Some(p) = all.get_mut(&id).filter(|p| p.turn == turn) {
                p.task = None;
                all.remove(&id);
                rt.wake_asks.notify_one();
            }
        }
        Err(e) => pairing_ended(&rt, &id, turn, "failed", Some(format!("{e:#}"))),
    }
}

/// The right code came: this is the owner, and this is where they read.
async fn bind(
    state: &AppState,
    adapter: &dyn Adapter,
    tokens: &Tokens,
    seen: &MessagingChannel,
    said: &Incoming,
) -> Result<()> {
    let audience = adapter
        .audience(tokens, &said.place)
        .await
        .map_err(|f| failed(state, seen, tokens, f))?;
    theirs_alone(&audience, &said.person, &seen.bot)?;
    let place = ChannelPlace {
        id: said.place.clone(),
        name: audience.name,
    };
    let (claimed, person) = (seen.claimed_at.clone(), said.person.clone());
    let now = hearthloom_core::time::now_utc();
    state.store.channel_change(
        &owner(),
        &seen.id,
        &here(state),
        "paired",
        (true, Some("it was paired again")),
        move |c| {
            if c.claimed_at != claimed {
                bail!("it was connected again meanwhile: make a new code");
            }
            // someone else's choices and places aren't this person's
            if c.person.as_deref() != Some(person.as_str()) {
                c.unpair();
                c.clearance = Clearance::nothing();
            }
            c.person = Some(person);
            c.dm = place.id.clone();
            c.place = place;
            c.paused = false;
            c.problem = None;
            // as when it is resumed: what was asked before isn't answered now
            c.ask_since = c.ask_since.take().map(|_| now);
            Ok(())
        },
    )?;
    Ok(())
}

/// THE AUDIENCE CHECK: the owner is there, and nobody else but the bot.
fn theirs_alone(audience: &Audience, person: &str, bot: &str) -> Result<()> {
    if !audience.private {
        bail!(
            "{} isn't a private place of your own: it is open, shared, or closed for good",
            audience.name
        );
    }
    let others = audience
        .people
        .iter()
        .filter(|p| *p != person && *p != bot)
        .count();
    if others > 0 {
        bail!(
            "{others} other {} in {}: nothing is sent where anyone but you can read it",
            if others == 1 {
                "person is"
            } else {
                "people are"
            },
            audience.name
        );
    }
    if !audience.people.iter().any(|p| p == person) {
        bail!("you aren't in {}", audience.name);
    }
    Ok(())
}

fn hour(text: &str) -> Result<chrono::NaiveTime> {
    chrono::NaiveTime::parse_from_str(text.trim(), "%H:%M")
        .map_err(|_| anyhow!("quiet hours are times like 22:00"))
}

fn quiet_from(given: &Value) -> Result<Option<QuietHours>> {
    if given.is_null() {
        return Ok(None);
    }
    let text = |k: &str| given[k].as_str().unwrap_or("").trim().to_string();
    let (from, to) = (hour(&text("from"))?, hour(&text("to"))?);
    if from == to {
        bail!("quiet hours need two different times");
    }
    let tz = text("tz");
    if tz.parse::<chrono_tz::Tz>().is_err() {
        bail!("say the time zone, like Europe/Paris");
    }
    Ok(Some(QuietHours {
        from: from.format("%H:%M").to_string(),
        to: to.format("%H:%M").to_string(),
        tz,
    }))
}

/// When the quiet hours going on at `now` end. None: it isn't quiet.
fn quiet_until(
    quiet: &QuietHours,
    now: chrono::DateTime<chrono::Utc>,
) -> Option<chrono::NaiveTime> {
    let zone: chrono_tz::Tz = quiet.tz.parse().ok()?;
    let (from, to) = (hour(&quiet.from).ok()?, hour(&quiet.to).ok()?);
    let at = now.with_timezone(&zone).time();
    let within = if from < to {
        at >= from && at < to
    } else {
        at >= from || at < to
    };
    within.then_some(to)
}

/// CHANGE WHAT THE OWNER CHOSE: only what is named.
/// `clearance` {memory, compartments} · `senders` "all" | [agent ids] ·
/// `place` a place's id, or "dm" · `places` {agent id: place's id | null} ·
/// `quiet` {from, to, tz} | null · `sees` {kind: level}, what an answer may
/// look up besides memories.
///
/// The provider is asked only about a place that is new: one held already is
/// looked at before each message, so a place that went wrong, or a provider
/// out of reach, never keeps the owner from showing less.
pub async fn settings(state: &AppState, id: &str, given: &Value) -> Result<()> {
    let (_, adapter, channel) = known(state, id)?;
    let fields = given.as_object().filter(|f| !f.is_empty()).ok_or_else(|| {
        anyhow!("say what to change: clearance, senders, place, places, quiet, sees")
    })?;
    let mut clearance = None;
    let mut senders = None;
    let mut quiet = None;
    let mut sees = BTreeMap::new();
    // (agent, or none for the channel's own; the place's id, or none to
    // give the agent's back)
    let mut moves: Vec<(Option<String>, Option<String>)> = Vec::new();
    let agents = crate::agents::jobs::agents_by_id(state);
    let agent = |id: &str| -> Result<String> {
        if !agents.contains_key(id) {
            bail!("there is no agent {id:?}");
        }
        Ok(id.to_string())
    };
    for (key, value) in fields {
        match key.as_str() {
            "clearance" => {
                let c = Clearance::check(value)?;
                clearance = Some(Clearance {
                    memory: c.memory,
                    compartments: c.compartments,
                    ..Clearance::nothing()
                });
            }
            "senders" => {
                senders = Some(match value {
                    Value::String(s) if s == "all" => ChannelSenders::All,
                    Value::Array(ids) => ChannelSenders::Only(
                        ids.iter()
                            .map(|v| agent(v.as_str().unwrap_or("")))
                            .collect::<Result<_>>()?,
                    ),
                    _ => bail!("senders is \"all\" or a list of agent ids"),
                });
            }
            "quiet" => quiet = Some(quiet_from(value)?),
            "sees" => sees = Sees::check(value)?.named(),
            "place" => moves.push((
                None,
                Some(
                    value
                        .as_str()
                        .ok_or_else(|| anyhow!("place is a place's id, or \"dm\""))?
                        .into(),
                ),
            )),
            "places" => {
                for (of, place) in value
                    .as_object()
                    .ok_or_else(|| anyhow!("places is agent id: place's id"))?
                {
                    moves.push((Some(agent(of)?), place.as_str().map(String::from)));
                }
            }
            other => bail!(
                "there is nothing called {other:?} here: clearance, senders, place, places, quiet, sees"
            ),
        }
    }
    let mut to: Vec<(Option<String>, Option<ChannelPlace>)> = Vec::new();
    if !moves.is_empty() {
        let person = channel
            .person
            .as_deref()
            .ok_or_else(|| anyhow!("pair it first"))?;
        for (of, place) in moves {
            let held = match &of {
                Some(agent) => channel.places.get(agent),
                None => Some(&channel.place),
            };
            let place = place.map(|p| if p == "dm" { channel.dm.clone() } else { p });
            if place.as_deref() == held.map(|p| p.id.as_str()) {
                continue;
            }
            let Some(place) = place else {
                to.push((of, None));
                continue;
            };
            // theirs alone since pairing
            if place == channel.dm {
                let name = "direct messages".into();
                to.push((of, Some(ChannelPlace { id: place, name })));
                continue;
            }
            let tokens = need_tokens(state, adapter.name(), id)?;
            let audience = adapter
                .audience(&tokens, &place)
                .await
                .map_err(|f| failed(state, &channel, &tokens, f))?;
            theirs_alone(&audience, person, &channel.bot)?;
            to.push((
                of,
                Some(ChannelPlace {
                    id: place,
                    name: audience.name,
                }),
            ));
        }
    }
    let person = channel.person.clone();
    // other senders count from now: nothing an agent said before is sent
    let afresh = senders.as_ref().is_some_and(|s| *s != channel.senders);
    state.store.channel_change(
        &owner(),
        id,
        &here(state),
        "changed",
        (afresh, None),
        move |c| {
            if c.person != person && !to.is_empty() {
                bail!("it was paired with someone else meanwhile: look again");
            }
            if let Some(clearance) = clearance {
                c.clearance = clearance;
            }
            if let Some(senders) = senders {
                c.senders = senders;
            }
            if let Some(quiet) = quiet {
                c.quiet = quiet;
            }
            c.sees.extend(sees);
            for (of, place) in to {
                match (of, place) {
                    (None, Some(place)) => c.place = place,
                    (Some(of), Some(place)) => {
                        c.places.insert(of, place);
                    }
                    (Some(of), None) => {
                        c.places.remove(&of);
                    }
                    (None, None) => {}
                }
            }
            c.problem = c.problem.take().filter(|p| p.tokens);
            Ok(())
        },
    )?;
    changed(state, id);
    Ok(())
}

/// What an answer may look up when it is first turned on: of what has a switch
/// of its own, only what the channel is sent already.
fn sees_at_first() -> BTreeMap<String, String> {
    let mut sees = Sees::nothing().named();
    sees.insert("agents".into(), "reports".into());
    sees
}

/// What the owner can do besides: `pause`, `resume`, `unpair`, `disconnect`,
/// and `answer-on` and `answer-off`, whether what they ask there is answered.
pub fn act(state: &AppState, id: &str, what: &str) -> Result<()> {
    let (rt, adapter, channel) = known(state, id)?;
    let name = adapter.name();
    let (noted, afresh, drop) = match what {
        "pause" => ("paused", true, Some(format!("{name} was paused"))),
        "resume" => ("resumed", true, None),
        "unpair" => ("unpaired", true, Some(format!("{name} was unpaired"))),
        "disconnect" => (
            "disconnected",
            true,
            Some(format!("{name} was disconnected")),
        ),
        "answer-on" if channel.person.is_none() => bail!("pair it first"),
        "answer-on" if channel.clearance.memory == MemoryLevel::None => {
            bail!("choose first what {name} may show: an answer shows no more than that")
        }
        "answer-on" => ("answers on", false, None),
        "answer-off" => ("answers off", false, None),
        other => bail!(
            "{other:?} is no action: pause, resume, unpair, disconnect, answer-on, answer-off"
        ),
    };
    if ["pause", "unpair", "disconnect"].contains(&what) {
        rt.pairing.lock().unwrap().remove(id);
    }
    let now = hearthloom_core::time::now_utc();
    state.store.channel_change(
        &owner(),
        id,
        &here(state),
        noted,
        (afresh, drop.as_deref()),
        |c| {
            match what {
                "pause" => c.paused = true,
                "resume" => {
                    c.paused = false;
                    c.problem = c.problem.take().filter(|p| p.tokens);
                    // what was asked meanwhile isn't answered now
                    c.ask_since = c.ask_since.take().map(|_| now);
                }
                "answer-on" => {
                    c.ask_since.get_or_insert(now);
                    for (kind, level) in sees_at_first() {
                        c.sees.entry(kind).or_insert(level);
                    }
                }
                "answer-off" => c.ask_since = None,
                _ => {
                    c.unpair();
                    c.closed = what == "disconnect";
                }
            }
            Ok(())
        },
    )?;
    if what == "disconnect" {
        forget_tokens(state, id)?;
    }
    changed(state, id);
    Ok(())
}

/// The private places it can be sent to besides the direct messages.
pub async fn places(state: &AppState, id: &str) -> Result<Value> {
    let (_, adapter, channel) = known(state, id)?;
    let tokens = need_tokens(state, adapter.name(), id)?;
    let found = adapter
        .places(&tokens)
        .await
        .map_err(|f| failed(state, &channel, &tokens, f))?;
    Ok(
        json!({"places": found.iter().map(|p| json!({"id": p.id, "name": p.name}))
        .collect::<Vec<_>>(), "how": adapter.setup()["place"]}),
    )
}

/// SEND A TEST, on the owner's own click: the same checks as any message, at
/// once and only once. `agent`: to that agent's place.
pub async fn test(state: &AppState, id: &str, agent: Option<&str>) -> Result<Value> {
    let (rt, adapter, channel) = known(state, id)?;
    let person = channel
        .person
        .as_deref()
        .ok_or_else(|| anyhow!("pair it first"))?;
    if channel.paused {
        bail!("{} is paused", adapter.name());
    }
    let tokens = need_tokens(state, adapter.name(), id)?;
    let place = channel.place_of(agent.unwrap_or(""));
    let audience = adapter
        .audience(&tokens, &place.id)
        .await
        .map_err(|f| failed(state, &channel, &tokens, f))?;
    theirs_alone(&audience, person, &channel.bot)?;
    let message = Message {
        key: format!("hl_test_{}", uuid::Uuid::new_v4().simple()),
        title: "This is a test from Hearthloom".into(),
        without_link: "Your agents' messages will look like this.".into(),
        ..Default::default()
    };
    let sent = adapter
        .send(&tokens, &place.id, None, &message)
        .await
        .map_err(|f| failed(state, &channel, &tokens, f))?;
    // a reply to it is for the bot too
    state.store.channel_ours(id, &place.id, &sent.root)?;
    state
        .store
        .channel_works(id, &here(state), &place.id)
        .context("noting that it works")?;
    if channel.problem.as_ref().is_some_and(|p| p.tokens) {
        deliver::check_again(state, adapter.as_ref(), &tokens, id).await?;
    }
    rt.poke(id);
    Ok(json!({"sent": true, "place": audience.name}))
}

/* ————— how it is shown ————— */

/// What becomes of one line in one channel, for the log's page.
fn delivery_of(name: &str, row: &OutboxRow, channel: Option<&MessagingChannel>) -> Value {
    let waits = || {
        let c = channel?;
        if let Some(until) = c
            .quiet
            .as_ref()
            .and_then(|q| quiet_until(q, chrono::Utc::now()))
        {
            return Some(format!("quiet hours until {}", until.format("%H:%M")));
        }
        let place = &c.place_of(&row.agent).id;
        let problem = c.problem.as_ref().filter(|p| p.holds(place));
        problem.map(|p| p.why.clone())
    };
    let (state, label, why) = match row.state.as_str() {
        "sent" => ("sent", format!("Sent to {name}"), None),
        "failed" => ("failed", format!("Not sent to {name}"), row.why.clone()),
        "kept" => ("kept", format!("Not sent to {name}"), row.why.clone()),
        _ => (
            "waiting",
            format!("Waiting for {name}"),
            waits().or(row.why.clone()),
        ),
    };
    json!({"channel": row.channel, "state": state, "label": label, "why": why,
           "at": (state == "sent").then_some(&row.updated_at)})
}

/// WHERE EACH LINE WENT, by its id: beside what the line itself says of being
/// kept here (`agent_log::view`).
pub fn deliveries(
    state: &AppState,
    lines: &[hearthloom_core::store::AgentLogRow],
) -> Result<HashMap<String, Vec<Value>>> {
    let channels = state.store.channels()?;
    if channels.is_empty() {
        return Ok(HashMap::new());
    }
    let rt = runtime(state);
    let name = |id: &str| {
        rt.adapter(id)
            .map_or_else(|_| id.to_string(), |a| a.name().to_string())
    };
    let ids: Vec<String> = lines.iter().map(|l| l.id.clone()).collect();
    let rows = state.store.outbox_of(&ids)?;
    let mut out: HashMap<String, Vec<Value>> = HashMap::new();
    for line in lines {
        let mut went: Vec<Value> = Vec::new();
        for c in &channels {
            let row = rows
                .get(&line.id)
                .into_iter()
                .flatten()
                .find(|r| r.channel == c.id);
            if let Some(row) = row {
                went.push(delivery_of(&name(&c.id), row, Some(c)));
            } else if c.sends() && c.senders.include(&line.agent) && line.at >= c.since {
                // the node that sends hasn't come to it yet
                went.push(json!({"channel": c.id, "state": "waiting",
                    "label": format!("Waiting for {}", name(&c.id)),
                    "why": (c.host != here(state)).then(|| format!("{} sends it", c.host_name))}));
            }
        }
        if !went.is_empty() {
            out.insert(line.id.clone(), went);
        }
    }
    Ok(out)
}

/// (waiting, failed in the last day): THE count, of the lines the channel may
/// be told of now. A line of the vault, or one that can still turn out to be,
/// is in neither, the owner's vault open or shut.
fn counts(state: &AppState, c: &MessagingChannel) -> Result<(usize, usize)> {
    let mut failed = Vec::new();
    let mut lines = Vec::new();
    for row in state.store.outbox_open(&c.id)? {
        let ended = row.state == "failed";
        if !ended && !c.senders.include(&row.agent) {
            continue;
        }
        if let Some(line) = state.store.agent_log_entry(&row.line)? {
            failed.push(ended);
            lines.push(line);
        }
    }
    let access = crate::agents::clearance::access_for_channel(state, &c.id, &c.clearance);
    let told = agent_log::shown(state, agent_log::Viewer::Channel(&access), &lines)?;
    let of = |which: bool| {
        let both = failed.iter().zip(&told);
        both.filter(|(f, t)| **f == which && t.is_some()).count()
    };
    Ok((of(false), of(true)))
}

/// `agents`: every agent there is, by id.
fn channel_view(
    state: &AppState,
    rt: &Runtime,
    c: &MessagingChannel,
    open: bool,
    agents: &HashMap<String, (AgentRow, String)>,
) -> Result<Value> {
    let mine = c.host == here(state);
    let (waiting, failed) = counts(state, c)?;
    let last_sent = state.store.outbox_last_sent(&c.id)?;
    let tokens = !mine || tokens_of(state, &c.id).is_some();
    let quiet_now = c
        .quiet
        .as_ref()
        .and_then(|q| quiet_until(q, chrono::Utc::now()))
        .map(|t| t.format("%H:%M").to_string());
    let status = if !tokens {
        "no_tokens"
    } else if c.person.is_none() {
        "connected"
    } else if c.paused {
        "paused"
    } else {
        "paired"
    };
    let pairing = rt.pairing.lock().unwrap().get(&c.id).map(|p| {
        let over = p.state == "listening" && p.until <= Instant::now();
        json!({"state": if over { "expired" } else { p.state }, "why": p.why,
               "expires_at": p.expires_at})
    });
    let last_seen = state
        .store
        .nodes()?
        .into_iter()
        .find(|n| n["node_id"] == c.host.as_str())
        .map(|n| n["last_seen"].clone());
    let reads = match c.clearance.memory {
        MemoryLevel::All => "everything but the vault".to_string(),
        MemoryLevel::None => "nothing: only that there is something to read".into(),
        // what they are named can say something of the record
        MemoryLevel::Compartments if !open => "only what you chose".into(),
        MemoryLevel::Compartments => format!("only {}", c.clearance.compartments.join(", ")),
    };
    // about one place, while the channel's own goes on
    let only = c.problem.as_ref().filter(|p| !p.holds(&c.place.id));
    let only = only.map(|p| {
        let named = c.places.values().find(|at| p.holds(&at.id));
        named.map_or("another place", |at| &at.name)
    });
    let problem = c
        .problem
        .as_ref()
        .map(|p| json!({"why": p.why, "at": p.at, "only": only, "tokens": p.tokens}));
    let mut seen = kinds_seen(&c.clearance, &c.sees());
    // what the compartments are named can say something of the record
    seen.iter_mut()
        .filter(|_| !open)
        .for_each(|k| k.only = None);
    // why no question there gets an answer, whoever it is for
    let cant = match c.clearance.memory {
        MemoryLevel::None => Some(ask::NO_ANSWERS.to_string()),
        // this node has nothing to answer with
        _ => (mine && state.llm.is_none()).then(|| crate::agents::ask_elsewhere(state).0),
    };
    let answers = json!({
        "on": c.ask_since.is_some(), "since": c.ask_since,
        "kinds": crate::agents::looks::kinds_json(&seen),
        "kept_days": ask::KEEP_DAYS,
        "cant": cant,
    });
    Ok(json!({
        "id": c.id, "status": status, "mine": mine, "answers": answers,
        "host": {"id": c.host, "name": c.host_name, "last_seen": last_seen},
        "workspace": c.workspace_name,
        "place": {"id": c.place.id, "name": c.place.name, "dm": c.place.id == c.dm},
        "places": c.places.iter().map(|(agent, p)| (agent.clone(), json!({"id": p.id,
            "name": p.name, "dm": p.id == c.dm,
            "why": ask::why_not_it(state, c, agent, agents)})))
            .collect::<serde_json::Map<_, _>>(),
        "memory": c.clearance.memory,
        "compartments": open.then_some(&c.clearance.compartments),
        "reads": reads,
        "senders": c.senders, "quiet": c.quiet, "quiet_until": quiet_now,
        "problem": problem, "pairing": pairing,
        "waiting": waiting, "failed_today": failed, "last_sent": last_sent,
        "gives_up_after_hours": CHANNEL_WAIT_HOURS,
    }))
}

/// Every channel there is or could be, for the page and the shell.
pub fn view(state: &AppState) -> Result<Value> {
    let rt = runtime(state);
    let open = !state.store.vault_status().0;
    let held = state.store.channels()?;
    // one look for all that is said of them
    let all = crate::agents::jobs::agents_by_id(state);
    let mut agents: Vec<(&str, &str)> = (all.values())
        .map(|(a, _)| (a.name.as_str(), a.id.as_str()))
        .collect();
    agents.sort();
    let channels = rt
        .adapters
        .iter()
        .map(|a| {
            let held = held.iter().find(|c| c.id == a.id() && !c.closed);
            Ok(json!({
                "id": a.id(), "name": a.name(), "setup": a.setup(),
                "tokens": a.tokens().iter().map(|t| json!({"id": t.id, "label": t.label,
                    "starts": t.starts, "whence": t.whence})).collect::<Vec<_>>(),
                "channel": held.map(|c| channel_view(state, &rt, c, open, &all)).transpose()?,
            }))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(json!({
        "channels": channels, "vault_open": open,
        "node": {"id": here(state), "name": crate::agents::node_name(state)},
        "agents": agents.iter().map(|(name, id)| json!({"id": id, "name": name}))
            .collect::<Vec<_>>(),
    }))
}
