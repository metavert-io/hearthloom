//! AN AGENT ANSWERS IN ITS OWN CHANNEL. What the owner writes in the place
//! that is one agent's own (core `MessagingChannel::agent_at`) is for that
//! agent: every message, in a thread or not.
//!
//! IT IS ASK THAT ANSWERS, with this node's model, as it answers any question
//! there. The agent doesn't run for it, wherever it lives. What it is for and
//! what it was told come with the question (`agents/memory.rs` `as_itself`),
//! and it reads what both the channel and the agent may
//! (`clearance::answers_as`).
//!
//! TOLD TO GO BY SOMETHING: "remember …", "keep", "forget" and "undo" need no
//! model (`Asked::is_told`). Otherwise the answer says that the message tells
//! it something (`Asked::goes_by`), and what is kept is never the model's to
//! word: it is the owner's own text, whole. A part of it can say the opposite
//! of the whole, so a part is only offered, and so is taking something back.
//!
//! ASKED FOR WORK, it makes a job of that agent's, which always waits for the
//! owner's OK in Hearthloom (`Asked::proposes`).
//!
//! WHAT CAME OF ANY OF THIS IS SAID BY HEARTHLOOM (`Own`), under the answer:
//! the model only says what it means to do.

use std::collections::{HashMap, HashSet};

use hearthloom_core::one_line;
use hearthloom_core::secrets::redact_secrets;
use hearthloom_core::store::{kinds_seen, Actor, AgentRow, AskTold, Guidance, NewAgentTask, Tells};

use super::*;
use crate::agents::clearance::{answers_as, channel_named};
use crate::agents::{all_agents, is_connected_app, propose_from_channel};
use crate::channels::quiet_until;

/// How much is repeated of words that were kept or taken back.
const REPEATED: usize = 200;
/// How much of a job's task its line says.
const TASK_CHARS: usize = 300;
/// A message outside any thread goes on with a conversation this recent.
const GOES_ON: i64 = 60 * 60;

const OTHERS_WORDS: &str = "others' words came with it, and only yours are kept";
const A_MENTION: &str = "a mention can't be kept, so write the name instead";
const NOT_YOURS: &str = "only your own words are kept, and those weren't";
const MEANWHILE: &str = "Not kept: something changed in Hearthloom meanwhile. Write it again.";
const A_JOB_WAITS: &str = "A job waits for your OK in Hearthloom.";

/// The agents that can have a place of their own: those Hearthloom runs, on
/// any node. A connected app is talked with where it is. Looked up only for a
/// place that one of them may have.
fn that_run(state: &AppState, c: &MessagingChannel, place: &str) -> Vec<AgentRow> {
    if !c.places.values().any(|p| p.id == place) {
        return vec![];
    }
    let all = all_agents(state).into_iter().map(|(agent, _)| agent);
    all.filter(|agent| !is_connected_app(agent)).collect()
}

/// …by their ids, for what the store asks while it is locked.
pub(super) fn ids_that_run(state: &AppState, c: &MessagingChannel, place: &str) -> HashSet<String> {
    let all = that_run(state, c, place).into_iter();
    all.map(|agent| agent.id).collect()
}

/// WHOSE OWN PLACE THIS IS, if it is one agent's.
pub(super) fn whose(state: &AppState, c: &MessagingChannel, place: &str) -> Option<AgentRow> {
    let all = that_run(state, c, place);
    let its = c.agent_at(place, &|id| all.iter().any(|a| a.id == id))?;
    all.iter().find(|a| a.id == its).cloned()
}

/// WHY AN AGENT ISN'T THE ONE WHO ANSWERS IN THE PLACE CHOSEN FOR IT, for the
/// page and the shell: `whose`, in words. None: it is, while answering is on.
/// `all`: every agent there is, by id.
pub(in crate::channels) fn why_not_it(
    state: &AppState,
    c: &MessagingChannel,
    agent: &str,
    all: &HashMap<String, (AgentRow, String)>,
) -> Option<String> {
    let place = &c.places.get(agent)?.id;
    let Some((it, _)) = all.get(agent) else {
        return Some("This agent is gone.".into());
    };
    if is_connected_app(it) {
        return Some(format!("{} answers in its own app.", name_of(it)));
    }
    if *place == c.dm {
        return Some("Ask answers in your direct messages.".into());
    }
    if *place == c.place.id {
        return Some("Your other agents write there too, so Ask answers there.".into());
    }
    let others = c
        .places
        .iter()
        .filter(|(id, p)| *id != agent && p.id == *place);
    let others = others.filter_map(|(id, _)| all.get(id).map(|(other, _)| other));
    let others = others.filter(|other| !is_connected_app(other));
    let mut others: Vec<String> = others.map(name_of).collect();
    others.sort();
    if !others.is_empty() {
        let verb = if others.len() == 1 { "writes" } else { "write" };
        let others = others.join(" and ");
        return Some(format!("{others} {verb} there too, so Ask answers there."));
    }
    if let Some((is, _)) = at_rest(state, it) {
        return Some(format!("It is {is}, so it doesn't answer."));
    }
    let problem = c.problem.as_ref().filter(|p| p.holds(place));
    problem.map(|p| {
        format!(
            "It can't answer there now: {}.",
            p.why.trim_end_matches('.')
        )
    })
}

/// What an answer there may read.
pub(super) fn access(state: &AppState, c: &MessagingChannel, agent: Option<&str>) -> KeyAccess {
    match agent {
        Some(agent) => answers_as(state, c, agent),
        None => access_for_answers(state, c),
    }
}

/// An agent that isn't to work now: how it is, and the way out of that.
fn at_rest(state: &AppState, agent: &AgentRow) -> Option<(&'static str, &'static str)> {
    if state.store.agent_stopped(&agent.id) {
        Some(("stopped", "Start it again"))
    } else if !agent.enabled {
        Some(("switched off", "Switch it on"))
    } else {
        None
    }
}

/// …and what is said for it.
pub(super) fn rests(state: &AppState, agent: &AgentRow) -> Option<Message> {
    let (is, what) = at_rest(state, agent)?;
    let name = name_of(agent);
    let said = format!("{name} is {is}, so it doesn't answer. {what} in Hearthloom.");
    Some(Message {
        link: link_to(&page_of(&agent.id, ""), "Open in Hearthloom"),
        ..words(said)
    })
}

/// A message outside any thread, in an agent's own place, goes on with the
/// newest conversation there, while that is recent.
pub(super) fn goes_on_from(state: &AppState, row: &ChannelAsk) -> Vec<ChannelAsk> {
    let since = chrono::Utc::now().timestamp() - GOES_ON;
    let mut all = (state.store)
        .channel_asks_lately(&row.channel, &row.place)
        .unwrap_or_default();
    all.retain(|a| unix(&a.at).is_some_and(|at| at >= since));
    all
}

fn name_of(agent: &AgentRow) -> String {
    one_line(&unseen::for_model(&agent.name))
}

fn page_of(agent: &str, tab: &str) -> String {
    let plain = |c: &char| c.is_ascii_alphanumeric() || *c == '_';
    let id: String = agent.chars().filter(plain).collect();
    match tab {
        "" => format!("#/agents/{id}"),
        tab => format!("#/agents/{id}/{tab}"),
    }
}

/// Words said back, on one line and without anyone's key.
fn quoted(text: &str, most: usize) -> String {
    let text = redact_secrets(&one_line(&unseen::for_model(text)));
    let text = text.trim();
    match text.chars().count() > most {
        true => format!("\"{}…\"", clip(text, most).trim_end()),
        false => format!("\"{text}\""),
    }
}

/* ————— what Hearthloom says of it ————— */

/// Hearthloom's own lines under an answer.
#[derive(Debug, Default)]
pub(super) struct Own {
    /// Nothing but the owner's words is repeated in them.
    lines: Vec<String>,
    /// The job's line, which has the model's words in it.
    job: Option<String>,
    /// (where in Hearthloom, what it says), in place of the answer's own.
    link: Option<(String, &'static str)>,
}

impl Own {
    /// Under the answer itself, or (`answered`: no) under what is said
    /// instead of it: then nothing of the model's is.
    pub(super) fn under(&self, message: Message, answered: bool) -> Message {
        let mut lines = self.lines.clone();
        if let Some(job) = &self.job {
            lines.push(if answered { job } else { A_JOB_WAITS }.to_string());
        }
        let link = self.link.as_ref();
        let link = link.and_then(|(path, label)| link_to(path, label));
        Message {
            note: (!lines.is_empty()).then(|| lines.join("\n")),
            link: link.or(message.link.clone()),
            ..message
        }
    }

    /// …or alone, when there are any.
    pub(super) fn alone(&self) -> Option<Message> {
        (!self.lines.is_empty()).then(|| words(self.lines.join("\n")))
    }
}

/// What the message did to what the agent was told, or offers to.
fn told_line(name: &str, told: &AskTold, said: &str) -> String {
    let short = quoted(said, REPEATED);
    // what is asked about is shown whole
    let whole = quoted(said, usize::MAX);
    match told {
        AskTold::Keep(_) => format!("Shall {name} remember this? {whole} Reply \"keep\"."),
        AskTold::Forget(_) => {
            format!("{name} was told: {whole} Reply \"forget\" to take it back.")
        }
        AskTold::Kept(_) => format!(
            "{name} will remember, from its next job on: {short} Reply \"undo\" to take it back."
        ),
        AskTold::Known(_) => format!("{name} had been told that already: {short}"),
        AskTold::Forgot(_) => {
            format!("{name} won't go by this any more: {short} Reply \"undo\" to put it back.")
        }
        AskTold::Unkept(_) => format!(
            "Taken back. {name} won't go by this any more: {short} Reply \"undo\" to put it back."
        ),
        AskTold::Unforgot(_) => {
            format!("Put back. {name} goes by this again: {short} Reply \"undo\" to take it back.")
        }
    }
}

fn not_kept(why: &str) -> String {
    format!("Not kept: {why}. Write \"remember: …\", and what follows is kept word for word.")
}

/// WHAT A QUESTION LEFT BEHIND, told from what was noted of it: for one that
/// was cut off, or whose answer can't be sent.
pub(super) fn left(state: &AppState, row: &ChannelAsk) -> Own {
    let mut own = Own::default();
    let (store, Some(agent)) = (&state.store, &row.agent) else {
        return own;
    };
    if let Some(told) = &row.told {
        let all = all_agents(state);
        let name = all.iter().find(|(a, _)| a.id == *agent);
        let name = name.map_or("It".into(), |(a, _)| name_of(a));
        let said = match told {
            AskTold::Keep(said) => Some(said.clone()),
            AskTold::Forget(id)
            | AskTold::Kept(id)
            | AskTold::Known(id)
            | AskTold::Forgot(id)
            | AskTold::Unkept(id)
            | AskTold::Unforgot(id) => {
                let held = store.agent_guidance_get(id).ok().flatten();
                held.map(|g| g.words)
            }
        };
        own.lines
            .extend(said.map(|said| told_line(&name, told, &said)));
    }
    if row.ask.is_some() {
        let about = store.outbox_about(&row.channel, &row.place, &row.thread);
        let (threads, _) = about.unwrap_or_default();
        let waits = |id: &String| {
            let job = store.agent_task(id).ok().flatten();
            job.is_some_and(|job| job.ask_id == row.ask && job.status == "proposed")
        };
        if threads.iter().any(waits) {
            own.job = Some(A_JOB_WAITS.into());
            own.link = Some(("#/agents/decisions".into(), "Decide in Hearthloom"));
        }
    }
    own
}

/* ————— what the message says ————— */

/// A whole message that needs no model.
#[derive(Debug, PartialEq)]
enum Command<'a> {
    Remember(&'a str),
    Keep,
    Forget,
    Undo,
}

fn command(text: &str) -> Option<Command<'_>> {
    let text = text.trim();
    let bare = text.trim_matches(|c: char| c.is_whitespace() || "\"'`“”‘’.!".contains(c));
    for (word, command) in [
        ("undo", Command::Undo),
        ("keep", Command::Keep),
        ("forget", Command::Forget),
    ] {
        if bare.eq_ignore_ascii_case(word) {
            return Some(command);
        }
    }
    let rest = after_word(text, "remember")?;
    let rest = after_word(rest.trim_start(), "that").unwrap_or(rest);
    let said = match after_a_colon(rest) {
        // word for word, whatever it is
        Some(words) => words.trim(),
        None if asks(rest) => return None,
        None => {
            let apart = |c: char| c.is_whitespace() || ",–—".contains(c);
            let words = rest.trim_matches(apart);
            words.strip_prefix("- ").unwrap_or(words).trim()
        }
    };
    (!said.is_empty()).then_some(Command::Remember(said))
}

/// What comes after the colon that `text` begins with. The one of an emoji's
/// name (":boat:") is none.
fn after_a_colon(text: &str) -> Option<&str> {
    let words = text.trim_start().strip_prefix(':')?;
    let apart = text.len() > words.len() + 1;
    (!apart || words.is_empty() || words.starts_with(char::is_whitespace)).then_some(words)
}

/// Is there a question in it? The mark inside an address is none. What isn't
/// plainly an address is one: the model then reads the message.
fn asks(text: &str) -> bool {
    text.split_whitespace().any(|word| {
        word.match_indices(['?', '？']).any(|(at, mark)| {
            let (before, after) = (&word[..at], &word[at + mark.len()..]);
            let address = before.contains("://") || before.contains('.') && before.contains('/');
            let query = |c: char| c.is_alphanumeric() || "_%$&=+/@~#".contains(c);
            !(address && after.starts_with(query))
        })
    })
}

/// What comes after `word`, when `text` begins with it.
fn after_word<'a>(text: &'a str, word: &str) -> Option<&'a str> {
    let (first, rest) = text.split_at_checked(word.len())?;
    let ends = !rest.starts_with(|c: char| c.is_alphanumeric() || "'’_".contains(c));
    (first.eq_ignore_ascii_case(word) && ends).then_some(rest)
}

/// Text with every run of white space as one space, and where each of its
/// characters begins in it.
fn flat(text: &str) -> Vec<(usize, char)> {
    let mut out: Vec<(usize, char)> = Vec::new();
    for (at, c) in text.char_indices() {
        let c = if c.is_whitespace() { ' ' } else { c };
        if c != ' ' || out.last().is_some_and(|(_, before)| *before != ' ') {
            out.push((at, c));
        }
    }
    while out.last().is_some_and(|(_, c)| *c == ' ') {
        out.pop();
    }
    out
}

/// Where `part` stands in `own`, word for word and in whole words, white
/// space aside: the owner's text, as they wrote it.
fn part_of<'a>(own: &'a str, part: &str) -> Option<&'a str> {
    let (whole, part) = (flat(own), flat(part));
    if part.is_empty() {
        return None;
    }
    let same = |at: &usize| {
        let here = &whole[*at..*at + part.len()];
        let inside = |at: Option<usize>| {
            let c = at.and_then(|at| whole.get(at)).map(|(_, c)| *c);
            c.is_some_and(|c| c.is_alphanumeric())
        };
        here.iter().zip(&part).all(|((_, a), (_, b))| a == b)
            && !(part[0].1.is_alphanumeric() && inside(at.checked_sub(1)))
            && !(part[part.len() - 1].1.is_alphanumeric() && inside(Some(at + part.len())))
    };
    let at = (0..=whole.len().checked_sub(part.len())?).find(same)?;
    let (last, c) = whole[at + part.len() - 1];
    Some(&own[whole[at].0..last + c.len_utf8()])
}

/// What of the message the answer would have kept.
#[derive(Debug, PartialEq)]
enum Keeps<'a> {
    Nothing,
    Whole,
    Part(&'a str),
    /// Words that aren't in it.
    Other,
}

fn keeps<'a>(own: &'a str, wanted: &Value) -> Keeps<'a> {
    // a yes or an undo with nothing to be said to tells nobody anything
    if command(own).is_some() {
        return Keeps::Nothing;
    }
    let bare = |text: &str| {
        let text: String = flat(text).iter().map(|(_, c)| *c).collect();
        text.trim_end_matches(['.', '!']).to_string()
    };
    match wanted {
        Value::Bool(true) => Keeps::Whole,
        Value::String(part) if part.trim().is_empty() => Keeps::Nothing,
        Value::String(part) if bare(part) == bare(own) => Keeps::Whole,
        Value::String(part) => part_of(own, part).map_or(Keeps::Other, Keeps::Part),
        _ => Keeps::Nothing,
    }
}

impl Asked {
    /// When it was written, as the store writes times. The provider's clock
    /// may be ahead of this one.
    fn written_at(&self) -> String {
        let now = chrono::Utc::now();
        let at = chrono::DateTime::from_timestamp(self.m.at, 0).unwrap_or(now);
        at.min(now)
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
    }

    /// Why none of this message can be kept as it is, if it can't.
    fn cant_keep(&self) -> Option<&'static str> {
        match () {
            () if self.m.mentions => Some(A_MENTION),
            () if !self.m.shared.is_empty() => Some(OTHERS_WORDS),
            () => None,
        }
    }

    fn tells(
        &mut self,
        c: &MessagingChannel,
        tells: Tells<'_>,
    ) -> Result<Option<(AskTold, Guidance)>> {
        let runs = ids_that_run(&self.state, c, &self.m.place);
        let (store, actor) = (&self.state.store, Actor::new(format!("human:{}", c.id)));
        let done = store.channel_ask_tells(&actor, c, &self.row, &|id| runs.contains(id), tells)?;
        if let Some((told, _)) = &done {
            self.row.told = Some(told.clone());
            crate::bus::touch(&self.state, "operational.changed");
        }
        Ok(done)
    }

    /// WHAT NEEDS NO MODEL, done, and what is said of it. None: an ordinary
    /// message, as "keep" is where nothing was offered.
    pub(super) fn is_told(&mut self, c: &MessagingChannel, agent: &AgentRow) -> Option<Message> {
        let (text, at) = (self.m.text.clone(), self.written_at());
        let what = command(&text)?;
        let tells = match &what {
            Command::Remember(said) => {
                if let Some(why) = self.cant_keep() {
                    return Some(words(not_kept(why)));
                }
                Tells::Words(said, &at)
            }
            Command::Keep => Tells::Keep(&at),
            Command::Forget => Tells::Forget,
            Command::Undo => Tells::Undo,
        };
        match self.tells(c, tells) {
            Ok(Some((told, held))) => Some(words(told_line(&name_of(agent), &told, &held.words))),
            Ok(None) if matches!(what, Command::Remember(_)) => Some(words(MEANWHILE)),
            Ok(None) => None,
            Err(e) => Some(words(format!("Nothing was changed: {e:#}."))),
        }
    }

    /// WHAT THE ANSWER CARRIED beside its words (`rlm::extras_of`), done or
    /// offered. `told`: what the agent goes by, as the answer was told it.
    pub(super) async fn carried(
        &mut self,
        c: &MessagingChannel,
        agent: &AgentRow,
        access: &KeyAccess,
        told: &[Guidance],
        extras: &Value,
    ) -> Own {
        let mut own = Own::default();
        if self.stands().is_none() {
            return own;
        }
        self.goes_by(c, agent, told, extras, &mut own);
        if extras["job"].is_object() {
            self.proposes(c, agent, access, &extras["job"], &mut own)
                .await;
        }
        self.says_it_reads_nothing(agent, &mut own);
        own
    }

    fn goes_by(
        &mut self,
        c: &MessagingChannel,
        agent: &AgentRow,
        told: &[Guidance],
        extras: &Value,
        own: &mut Own,
    ) {
        let (name, text) = (name_of(agent), self.m.text.clone());
        let keeps = keeps(&text, &extras["keep"]);
        if let (Some(why), false) = (self.cant_keep(), keeps == Keeps::Nothing) {
            return own.lines.push(not_kept(why));
        }
        let (offer, said) = match keeps {
            Keeps::Whole => {
                let at = self.written_at();
                let line = match self.tells(c, Tells::Words(text.trim(), &at)) {
                    Ok(Some((told, held))) => told_line(&name, &told, &held.words),
                    Ok(None) => MEANWHILE.into(),
                    Err(e) => format!("Not kept: {e:#}."),
                };
                return own.lines.push(line);
            }
            Keeps::Other => return own.lines.push(not_kept(NOT_YOURS)),
            Keeps::Part(part) => (AskTold::Keep(part.into()), part.to_string()),
            Keeps::Nothing => {
                let n = &extras["forget"];
                let Some(n) = n
                    .as_u64()
                    .or(n.as_str().and_then(|n| n.trim().parse().ok()))
                else {
                    return;
                };
                let at = usize::try_from(n).ok().and_then(|n| n.checked_sub(1));
                let Some(held) = at.and_then(|at| told.get(at)) else {
                    own.link = Some((page_of(&agent.id, "memory"), "What it was told"));
                    let unclear = "Nothing was taken back: it isn't clear which of the things";
                    return own.lines.push(format!("{unclear} {name} was told."));
                };
                (AskTold::Forget(held.id.clone()), held.words.clone())
            }
        };
        own.lines.push(told_line(&name, &offer, &said));
        self.row.told = Some(offer);
        self.note();
    }

    /// WORK IT WAS ASKED FOR, as a job of the agent's. What is behind it is
    /// read as the answer was; the job is made as Ask makes one.
    async fn proposes(
        &mut self,
        c: &MessagingChannel,
        agent: &AgentRow,
        access: &KeyAccess,
        job: &Value,
        own: &mut Own,
    ) {
        let Some(ask) = self.row.ask.clone() else {
            return;
        };
        let (st, id) = (self.state.clone(), ask.clone());
        let asker = format!("agent:{}", channel_named(&c.id));
        let asked = Scoped::new(answer_scope(access), async move {
            let read = move || crate::http::asked_in_channel(&st, &id, &asker);
            crate::scoped::spawn_blocking(read).await
        });
        let asked = asked.await.map_err(anyhow::Error::from).and_then(|a| a);
        let (st, id, job) = (self.state.clone(), agent.id.clone(), job.clone());
        let (seen, row) = (self.seen.clone(), self.row.clone());
        let there = self.adapter.name();
        let made = match asked {
            Ok(asked) => {
                let proposes = move || {
                    let make = |actor: &Actor, job: &NewAgentTask<'_>| {
                        let runs = ids_that_run(&st, &seen, &row.place);
                        let runs = |id: &str| runs.contains(id);
                        st.store.channel_ask_job(actor, &seen, &row, &runs, job)
                    };
                    let card = propose_from_channel(&st, &id, &ask, there, &asked, &job, &make)?;
                    Ok::<_, anyhow::Error>((card, asked))
                };
                let made = tokio::task::spawn_blocking(proposes).await;
                made.map_err(anyhow::Error::from).and_then(|made| made)
            }
            Err(e) => Err(e),
        };
        let (card, asked) = match made {
            Ok(made) => made,
            Err(e) => return own.lines.push(format!("No job was made: {e:#}")),
        };
        let task = &card["task"];
        if task["status"] != "proposed" {
            let why = task["error"].as_str().unwrap_or("it was refused");
            return own.lines.push(format!("No job was made: {why}"));
        }
        // cut back, it is told the owner's own words
        let brief = match task["brief_limited"].is_null() {
            true => task["brief"].as_str().unwrap_or(""),
            false => asked.request.as_str(),
        };
        let brief = quoted(brief, TASK_CHARS);
        own.job = Some(format!("This waits for your OK: {brief}"));
        if !self.is_told_that_it_waits(c, &agent.id, asked.sensitive) {
            own.link = Some(("#/agents/decisions".into(), "Decide in Hearthloom"));
        }
    }

    /// Will the message that the job needs the owner, which has the way to
    /// decide it, come here too (`deliver.rs`)?
    fn is_told_that_it_waits(&self, c: &MessagingChannel, agent: &str, sensitive: bool) -> bool {
        let quiet = c.quiet.as_ref();
        let quiet = quiet.is_some_and(|q| quiet_until(q, chrono::Utc::now()).is_some());
        let comms = self.state.store.agent_comms(agent).unwrap_or_default();
        let says = comms.moments.iter().any(|m| m == "needs_you");
        c.sends() && !quiet && !sensitive && c.senders.include(agent) && says
    }

    /// An agent that may look up nothing of the owner's answers from what it
    /// is for and was told. Said with the first answer there in a day.
    fn says_it_reads_nothing(&self, agent: &AgentRow, own: &mut Own) {
        let store = &self.state.store;
        let kinds = match (
            store.resolve_clearance(&agent.id),
            store.agent_sees(&agent.id),
        ) {
            (Ok(held), Ok(sees)) => kinds_seen(&held.clearance, &sees),
            _ => vec![],
        };
        let reads = |k: &hearthloom_core::store::KindSeen| k.level != "off" && k.id != "agents";
        let (row, before) = (&self.row, &self.row.message);
        let lately = store.channel_asks_lately(&row.channel, &row.place);
        let said = |a: &ChannelAsk| a.message != *before && a.agent == row.agent && a.ask.is_some();
        if kinds.iter().any(reads) || lately.unwrap_or_default().iter().any(said) {
            return;
        }
        own.lines.push(format!(
            "{} can't read anything of yours yet, so it goes by what you tell it.",
            name_of(agent)
        ));
        let way = (page_of(&agent.id, "access"), "Choose what it may read");
        own.link.get_or_insert(way);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_what_needs_no_model() {
        for (text, what) in [
            ("undo", Command::Undo),
            (" \"Undo.\" ", Command::Undo),
            ("Keep!", Command::Keep),
            ("forget", Command::Forget),
            (
                "Remember: sign with  A.H.",
                Command::Remember("sign with  A.H."),
            ),
            (
                "remember that I'm away in March",
                Command::Remember("I'm away in March"),
            ),
            (
                "REMEMBER no emojis\nand no tables",
                Command::Remember("no emojis\nand no tables"),
            ),
            ("remember that's over", Command::Remember("that's over")),
        ] {
            assert_eq!(command(text), Some(what), "{text}");
        }
        for (text, kept) in [
            // "that" is the owner's own word where it isn't the command's
            ("remember, that buoy is red", "that buoy is red"),
            ("remember - that buoy is red", "that buoy is red"),
            ("remember: that buoy is red", "that buoy is red"),
            ("remember that: that buoy is red", "that buoy is red"),
            ("remember -5 is cold", "-5 is cold"),
            ("remember — no emojis", "no emojis"),
            // after a colon, whatever it is
            ("remember: why?", "why?"),
            ("Remember : ask \"who?\" first", "ask \"who?\" first"),
            ("remember:- no emojis", "- no emojis"),
            ("remember: undo", "undo"),
            // what is no question, and what is no colon
            (
                "remember to read https://x.example/?q=1",
                "to read https://x.example/?q=1",
            ),
            (
                "remember (x.example/boats?of=ours&all=1)",
                "(x.example/boats?of=ours&all=1)",
            ),
            (
                "remember https://x.example/?_page=2",
                "https://x.example/?_page=2",
            ),
            (
                "remember x.example/boats?%6Furs=1 is the list",
                "x.example/boats?%6Furs=1 is the list",
            ),
            ("remember :boat: means ready", ":boat: means ready"),
            ("remember that :boat: means ready", ":boat: means ready"),
        ] {
            assert_eq!(command(text), Some(Command::Remember(kept)), "{text}");
        }
        for ordinary in [
            "",
            "remember",
            "remember: ",
            "remember that:",
            "remember, ",
            "remember?",
            "remember when we counted the boats?",
            "remember the boats? They're red.",
            "remember that (the boats?)",
            "remember why?—please explain",
            "remember why?please",
            "remember the boats？",
            "remember what https://x.example/?q=1 said?",
            "remember https://x.example/why?—please",
            "remembering the boats",
            "Do you remember the boats",
            "keep going",
            "undo that",
            "forget it all",
            "rémember x",
        ] {
            assert_eq!(command(ordinary), None, "{ordinary}");
        }
    }

    /// What is kept is the owner's own text, never what the model made of it.
    #[test]
    fn test_only_the_owners_own_words_are_kept() {
        let own = "Thanks! From now on,\n  never send mail on Sundays. What's next?";
        assert_eq!(keeps(own, &json!(true)), Keeps::Whole);
        let same = json!(" Thanks! From now on, never send mail on Sundays. What's next? ");
        assert_eq!(keeps(own, &same), Keeps::Whole);
        assert_eq!(
            keeps(own, &json!("From now on, never send mail on Sundays")),
            Keeps::Part("From now on,\n  never send mail on Sundays")
        );
        for other in [
            // half a word, which would say the opposite
            "ever send mail on Sundays",
            "never send mail on Sunday",
            "Never send mail on Sundays",
            "don't mail on Sundays",
        ] {
            assert_eq!(keeps(own, &json!(other)), Keeps::Other, "{other}");
        }
        for nothing in [json!(false), json!(null), json!("  "), json!(1), json!({})] {
            assert_eq!(keeps(own, &nothing), Keeps::Nothing, "{nothing}");
        }
        assert_eq!(keeps("Keep.", &json!(true)), Keeps::Nothing);
    }

    #[test]
    fn test_what_is_repeated_holds_no_key() {
        let said = quoted("the key is\nhl_made-up-for-this-test", 200);
        assert!(!said.contains("made-up"), "{said}");
        assert_eq!(quoted("a b  c", 3), "\"a b…\"");
    }
}
