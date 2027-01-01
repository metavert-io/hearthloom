//! SENDING what agents told the owner. One loop on the node that hosts a
//! channel, one message at a time, oldest first, about one a second.
//!
//! Right before each: the channel is read again, the hours are asked, what
//! this channel may be shown of the line NOW (`agent_log::shown`, THE
//! decision; nothing is judged here), and the place's readers
//! (`theirs_alone`). Words it may not have go as a line and a link. A line of
//! the vault goes not at all: it is asked about FIRST, so that it is never
//! the reason for a look at a place, a problem or a failure.
//!
//! AT LEAST ONCE. A row is marked `sending` before the request. When the
//! answer is lost, or the node stops in between, the message is looked for
//! by its key, from its first attempt on, before it is sent again. Only if
//! the provider doesn't show it though it arrived could it come twice.
//!
//! WHAT CAN'T GO HOLDS UP NOTHING ELSE. The whole channel waits only for what
//! is the whole channel's: asked to slow down, or the tokens refused. A place
//! that fails waits alone, so what goes there keeps its order; a message that
//! fails, that can't be looked for or that can't be read waits alone too.
//! What couldn't be sent for `CHANNEL_WAIT_HOURS` is given up, and says why.

use std::time::{Duration, Instant};

use anyhow::Result;
use hearthloom_core::store::{
    AgentLogRow, MessagingChannel, OutboxRow, Sent, CHANNEL_WAIT_HOURS, LOG_NOTE, NOT_ITS,
};
use hearthloom_core::unseen;
use sha2::{Digest, Sha256};

use super::{
    here, quiet_until, runtime, sealed_path, theirs_alone, tokens_of, Adapter, Fault, Message,
    Runtime, Tokens, AUDIENCE_FOR,
};
use crate::agents::agent_log;
use crate::AppState;

const EVERY: Duration = Duration::from_secs(5);
/// Between tries, the last one from then on.
const BACK_OFF: &[u64] = &[10, 30, 60, 120, 300, 600, 900];
/// How often one message is tried that the provider keeps failing on.
const TRIES: i64 = 10;
/// How long a line may wait to be told what may be shown of it: its report
/// can still be on its way here.
const DECIDE_MINUTES: i64 = 15;
/// How long one that may have arrived is looked for. Less than a message may
/// wait, so the rest of its thread, as old as it is, can still go.
const LOOK_HOURS: i64 = CHANNEL_WAIT_HOURS - 1;
/// Between looks at what only the owner can put right.
const LOOK_AGAIN: Duration = Duration::from_secs(300);
/// Before the next message, when the provider failed on one or at one place.
const BREATH: Duration = Duration::from_secs(10);
/// Sent in one go, and looked at: a bound, so that one channel can't keep the
/// others waiting.
const AT_ONCE: (usize, usize) = (50, 1000);

pub async fn run_loop(state: AppState) {
    let rt = runtime(&state);
    let mut trimmed: Option<Instant> = None;
    loop {
        tokio::select! {
            () = tokio::time::sleep(EVERY) => {}
            () = rt.wake.notified() => {}
        }
        // fenced by its provisioner: nothing goes out
        if state.killswitch.load(std::sync::atomic::Ordering::Relaxed) {
            continue;
        }
        if let Err(e) = tick(&state).await {
            tracing::warn!("messaging channels: {e:#}");
        }
        if trimmed.is_none_or(|t| t.elapsed() > Duration::from_secs(3600)) {
            trimmed = Some(Instant::now());
            let _ = state.store.outbox_trim();
        }
    }
}

/// What to do after a message.
enum Then {
    Next,
    /// Nothing was asked of the provider: no need to wait.
    Again,
    Stop,
    Hold(Duration),
}

/// Send what is due, in every channel this node hosts.
pub(super) async fn tick(state: &AppState) -> Result<()> {
    for c in state.store.channels()? {
        // one that can't be gone through doesn't end the others' turn
        if let Err(e) = channel_turn(state, &c).await {
            tracing::warn!("channel {}: {e:#}", c.id);
        }
    }
    Ok(())
}

async fn channel_turn(state: &AppState, c: &MessagingChannel) -> Result<()> {
    let rt = runtime(state);
    let me = here(state);
    let (st, id) = (state.clone(), c.id.clone());
    if c.host != me || c.closed {
        // another node took it over: this one must be able to send no more
        if sealed_path(state, &c.id).exists() {
            tokio::task::spawn_blocking(move || super::forget_tokens(&st, &id)).await??;
        }
        return Ok(());
    }
    let Ok(adapter) = rt.adapter(&c.id) else {
        return Ok(());
    };
    state.store.outbox_fill(&c.id, &me)?;
    if !c.sends() || rt.held(&c.id) {
        return Ok(());
    }
    let Some(tokens) = tokio::task::spawn_blocking(move || tokens_of(&st, &id)).await? else {
        let why = "this node no longer has the tokens: connect it again";
        state.store.channel_problem(&c.id, &me, why, None, false)?;
        rt.hold(&c.id, LOOK_AGAIN);
        return Ok(());
    };
    if c.problem.as_ref().is_some_and(|p| p.tokens) && !rt.checked_lately(&c.id) {
        check_again(state, adapter.as_ref(), &tokens, &c.id).await?;
    }
    let (mut sent, mut seen) = (0, 0);
    while sent < AT_ONCE.0 && seen < AT_ONCE.1 {
        seen += 1;
        match one(state, &rt, adapter.as_ref(), &tokens, &c.id).await? {
            Then::Next => {
                sent += 1;
                tokio::time::sleep(rt.pace).await;
            }
            Then::Again => {}
            Then::Stop => break,
            Then::Hold(time) => {
                rt.hold(&c.id, time);
                break;
            }
        }
    }
    Ok(())
}

fn after(time: Duration) -> String {
    (chrono::Utc::now() + chrono::Duration::from_std(time).unwrap_or_default())
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn older_than(at: &str, time: chrono::Duration) -> bool {
    chrono::DateTime::parse_from_rfc3339(at).is_ok_and(|t| chrono::Utc::now() - time > t)
}

/// The same at every attempt, and says nothing of the line.
fn key_of(row: &OutboxRow) -> String {
    let hash = Sha256::digest(format!("{}\n{}", row.channel, row.line));
    let hex: String = hash.iter().take(16).map(|b| format!("{b:02x}")).collect();
    format!("hl_{hex}")
}

/// How long after this many attempts.
fn step(row: &OutboxRow) -> Duration {
    let mut step = BACK_OFF[(row.attempts.max(0) as usize).min(BACK_OFF.len() - 1)];
    // one that never got as far as being tried
    if older_than(&row.queued_at, chrono::Duration::minutes(10)) {
        step = step.max(120);
    }
    Duration::from_secs(step)
}

async fn one(
    state: &AppState,
    rt: &Runtime,
    adapter: &dyn Adapter,
    tokens: &Tokens,
    id: &str,
) -> Result<Then> {
    let me = here(state);
    let store = &state.store;
    let Some(c) = store.channel(id)?.filter(|c| c.sends() && c.host == me) else {
        return Ok(Then::Stop);
    };
    let quiet = c.quiet.as_ref();
    if quiet.is_some_and(|q| quiet_until(q, chrono::Utc::now()).is_some()) {
        return Ok(Then::Stop);
    }
    let apart = rt.held_places(id);
    let held = |r: &OutboxRow| r.state != "sending" && apart.contains(&c.place_of(&r.agent).id);
    let Some(row) = store.outbox_next(id, held)? else {
        return Ok(Then::Stop);
    };
    let key = key_of(&row);
    let given_up = older_than(&row.queued_at, chrono::Duration::hours(CHANNEL_WAIT_HOURS));
    if row.state == "sending" {
        let given_up = older_than(&row.queued_at, chrono::Duration::hours(LOOK_HOURS));
        return look(state, adapter, tokens, &c, &row, &key, given_up).await;
    }
    if !c.senders.include(&row.agent) {
        store.outbox_settle(&row, &Sent::Kept(NOT_ITS.into()))?;
        return Ok(Then::Again);
    }

    let (st, channel, line) = (state.clone(), c.clone(), row.line.clone());
    let said = crate::scoped::spawn_blocking(move || say(&st, &channel, &line)).await;
    let mut message = match said.map_err(anyhow::Error::from).and_then(|said| said) {
        Ok(Say::This(message)) => *message,
        Ok(Say::Nothing(why)) => {
            store.outbox_settle(&row, &Sent::Kept(why.into()))?;
            return Ok(Then::Again);
        }
        Ok(Say::NotYet)
            if older_than(&row.queued_at, chrono::Duration::minutes(DECIDE_MINUTES)) =>
        {
            let why = "it is in your vault, or its report isn't here";
            store.outbox_settle(&row, &Sent::Kept(why.into()))?;
            return Ok(Then::Again);
        }
        Ok(Say::NotYet) => {
            let next_at = after(Duration::from_secs(20));
            store.outbox_settle(&row, &Sent::Deciding { next_at })?;
            return Ok(Then::Again);
        }
        Err(e) => {
            tracing::warn!("channel {id}: a message couldn't be read: {e:#}");
            let outcome = match given_up {
                true => Sent::Kept("what it may show couldn't be told".into()),
                false => Sent::Deciding {
                    next_at: after(LOOK_AGAIN),
                },
            };
            store.outbox_settle(&row, &outcome)?;
            return Ok(Then::Again);
        }
    };
    let place = c.place_of(&row.agent).id.clone();
    if given_up {
        let problem = c.problem.as_ref().filter(|p| p.holds(&place));
        let why = row.why.clone().or(problem.map(|p| p.why.clone()));
        store.outbox_settle(
            &row,
            &Sent::Never(match why {
                Some(why) => format!("it couldn't be sent for a day: {why}"),
                None => "it couldn't be sent for a day".into(),
            }),
        )?;
        return Ok(Then::Again);
    }

    let known = (id.to_string(), place.clone());
    let fresh = |t: &Instant| t.elapsed() < AUDIENCE_FOR;
    let seen = rt.audience.lock().unwrap().get(&known).is_some_and(fresh);
    if !seen {
        let person = c.person.as_deref().unwrap_or("");
        let wrong = match adapter.audience(tokens, &place).await {
            Ok(audience) => theirs_alone(&audience, person, &c.bot)
                .err()
                .map(|e| Fault::Place(format!("{e:#}"))),
            Err(fault) => Some(fault),
        };
        if let Some(fault) = wrong {
            return later(state, rt, tokens, &c, &row, &place, &fault);
        }
        rt.audience.lock().unwrap().insert(known, Instant::now());
        // that took a while: what it may be shown is asked again
        return Ok(Then::Again);
    }

    message.key = key;
    let root = store.outbox_root(id, &place, &row.thread)?;
    if !store.outbox_take(&row, &c, &place, root.as_deref())? {
        // something changed since: look at all of it again
        return Ok(Then::Hold(Duration::ZERO));
    }
    match adapter
        .send(tokens, &place, root.as_deref(), &message)
        .await
    {
        Ok(receipt) => {
            store.outbox_settle(&row, &Sent::Yes { root: receipt.root })?;
            store.channel_works(id, &me, &place)?;
            crate::bus::touch(state, "operational.changed");
            Ok(Then::Next)
        }
        Err(Fault::Message(why)) => {
            store.outbox_settle(&row, &Sent::Never(why))?;
            Ok(Then::Next)
        }
        // it began none, or that didn't help
        Err(Fault::Thread) if root.is_none() || row.attempts >= TRIES => {
            store.outbox_settle(&row, &Sent::Never(Fault::Thread.why()))?;
            Ok(Then::Next)
        }
        Err(Fault::Thread) => {
            store.outbox_root_gone(id, &place, &row.thread)?;
            let why = Fault::Thread.why();
            let next_at = after(Duration::ZERO);
            store.outbox_settle(&row, &Sent::Later { why, next_at })?;
            Ok(Then::Next)
        }
        Err(fault @ Fault::Unknown(_)) => {
            // its request may be on its way still
            let wait = match row.attempts {
                0 => Duration::from_secs(5),
                _ => step(&row),
            };
            let next_at = after(wait);
            store.outbox_settle(&row, &Sent::Unknown { next_at })?;
            if lasting(&row) {
                tell(state, &c, tokens, &fault, Some(&place))?;
            }
            Ok(Then::Hold(BREATH.min(wait)))
        }
        Err(fault) => {
            // the audience may be what changed
            rt.audience.lock().unwrap().remove(&known);
            later(state, rt, tokens, &c, &row, &place, &fault)
        }
    }
}

/// It may have arrived: look for it where it was sent, in the thread it was
/// sent into then, whatever began since.
async fn look(
    state: &AppState,
    adapter: &dyn Adapter,
    tokens: &Tokens,
    c: &MessagingChannel,
    row: &OutboxRow,
    key: &str,
    given_up: bool,
) -> Result<Then> {
    let store = &state.store;
    let there = row.place.clone().unwrap_or_default();
    // from the first time it was sent, and a little: the clocks differ
    let tried = row.tried_at.as_deref().unwrap_or(&row.queued_at);
    let since =
        chrono::DateTime::parse_from_rfc3339(tried).map_or(0, |t| (t.timestamp() - 300).max(0));
    let unknown = || Sent::Never("it isn't known whether it arrived".into());
    let found = adapter
        .find(tokens, &there, row.root.as_deref(), key, since)
        .await;
    let (outcome, then) = match found {
        Ok(Some(receipt)) => {
            store.channel_works(&c.id, &here(state), &there)?;
            (Sent::Yes { root: receipt.root }, Then::Next)
        }
        Ok(None) if row.attempts >= TRIES => {
            let why = format!("{} failed on it {TRIES} times", adapter.name());
            (Sent::Never(why), Then::Next)
        }
        Ok(None) => {
            let why = format!("{} didn't take it: trying again", adapter.name());
            let next_at = after(Duration::ZERO);
            (Sent::Later { why, next_at }, Then::Next)
        }
        // it was in a place or a thread that is gone
        Err(Fault::Thread | Fault::Place(_)) => (unknown(), Then::Next),
        Err(_) if given_up => (unknown(), Then::Next),
        Err(Fault::Busy(time)) => {
            let next_at = after(time);
            (Sent::Unknown { next_at }, Then::Hold(time))
        }
        Err(fault @ Fault::Down(_)) => {
            if lasting(row) {
                tell(state, c, tokens, &fault, None)?;
            }
            let next_at = after(step(row));
            (Sent::Unknown { next_at }, Then::Hold(BREATH))
        }
        // it can't be looked for now, so it isn't sent again
        Err(fault) => {
            tell(state, c, tokens, &fault, Some(&there))?;
            let next_at = after(LOOK_AGAIN);
            (Sent::Unknown { next_at }, Then::Next)
        }
    };
    store.outbox_settle(row, &outcome)?;
    Ok(then)
}

/// Nothing arrived: it waits, and with it what the fault is about — the whole
/// channel, or its place.
fn later(
    state: &AppState,
    rt: &Runtime,
    tokens: &Tokens,
    c: &MessagingChannel,
    row: &OutboxRow,
    place: &str,
    fault: &Fault,
) -> Result<Then> {
    let then = match fault {
        Fault::Busy(time) => Then::Hold(*time),
        Fault::Account(_) => {
            tell(state, c, tokens, fault, None)?;
            Then::Hold(LOOK_AGAIN)
        }
        Fault::Place(_) => {
            tell(state, c, tokens, fault, Some(place))?;
            rt.hold_place(&c.id, place, LOOK_AGAIN);
            Then::Next
        }
        _ => {
            if lasting(row) {
                let about = (!matches!(fault, Fault::Down(_))).then_some(place);
                tell(state, c, tokens, fault, about)?;
            }
            rt.hold_place(&c.id, place, step(row));
            Then::Hold(BREATH)
        }
    };
    state.store.outbox_settle(
        row,
        &Sent::Later {
            why: fault.why(),
            // the holds are in memory: a restart asks sooner, at worst
            next_at: match fault {
                Fault::Busy(time) => after(*time),
                _ => after(Duration::ZERO),
            },
        },
    )?;
    Ok(then)
}

/// More than a hiccup?
fn lasting(row: &OutboxRow) -> bool {
    row.attempts >= 1 || older_than(&row.queued_at, chrono::Duration::minutes(1))
}

/// Do the tokens held pass their whole check now? Then they aren't the
/// problem any more. That a message went is no proof: it needs only some of
/// what they are for.
pub(super) async fn check_again(
    state: &AppState,
    adapter: &dyn Adapter,
    tokens: &Tokens,
    id: &str,
) -> Result<()> {
    if adapter.check(tokens).await.is_ok() && state.store.channel_tokens_good(id, &here(state))? {
        crate::bus::touch(state, "operational.changed");
    }
    Ok(())
}

/// Tell the owner why nothing is sent, there or at all. `used`: the tokens it
/// failed with. That they are refused says nothing of those entered since.
pub(super) fn tell(
    state: &AppState,
    c: &MessagingChannel,
    used: &Tokens,
    fault: &Fault,
    place: Option<&str>,
) -> Result<()> {
    let why = fault.why();
    let tokens = matches!(fault, Fault::Account(_));
    let rt = runtime(state);
    // none are entered while these are compared and the problem is kept
    let _turn = rt.turn.lock().unwrap();
    if tokens && rt.tokens.lock().unwrap().get(&c.id) != Some(used) {
        return Ok(());
    }
    if (state.store).channel_problem(&c.id, &here(state), &why, place, tokens)? {
        tracing::warn!("channel {}: {why}", c.id);
        crate::bus::touch(state, "operational.changed");
    }
    Ok(())
}

/* ————— what is said ————— */

pub(super) enum Say {
    This(Box<Message>),
    /// Nothing, for good.
    Nothing(&'static str),
    /// It can't be told yet.
    NotYet,
}

/// The message for one line: Hearthloom's words, and as much of the line's
/// own as this channel may be shown now.
pub(super) fn say(state: &AppState, c: &MessagingChannel, line: &str) -> Result<Say> {
    let Some(row) = state.store.agent_log_entry(line)? else {
        return Ok(Say::Nothing("it is no longer kept"));
    };
    let access = crate::agents::clearance::access_for_channel(state, &c.id, &c.clearance);
    let shown = agent_log::shown(
        state,
        agent_log::Viewer::Channel(&access),
        std::slice::from_ref(&row),
    )?;
    let Some(shown) = shown.into_iter().next().flatten() else {
        return Ok(Say::NotYet);
    };
    // no key of anyone's leaves in a report
    let clean = |text: &str| {
        let text = unseen::for_model(text);
        hearthloom_core::secrets::redact_secrets(text.trim())
    };
    let filled = |show: bool, text: &str| Some(clean(text)).filter(|t| show && !t.is_empty());
    let about = filled(shown.about, &row.about);
    let text = filled(shown.text, &row.text);
    let whole = text.is_some() || (row.text.is_empty() && about.is_some());
    let (path, label) = way_to(&row, whole);
    Ok(Say::This(Box::new(Message {
        key: String::new(),
        title: title_of(&row),
        about,
        text,
        note: None,
        link: crate::oauth::public_base().map(|base| (format!("{base}/{path}"), label.into())),
        without_link: format!("{label}."),
        loud: !["started", LOG_NOTE].contains(&row.moment.as_str()),
    })))
}

fn title_of(row: &AgentLogRow) -> String {
    let name = unseen::for_model(&row.agent_name);
    let name = hearthloom_core::one_line(&name);
    match row.moment.as_str() {
        "started" => format!("{name} started"),
        "finished" => format!("{name} finished"),
        "didnt_finish" => format!("{name} didn't finish"),
        "needs_you" => format!("{name} needs you"),
        _ => format!("A note from {name}"),
    }
}

/// Where in Hearthloom it is read or decided.
fn way_to(row: &AgentLogRow, whole: bool) -> (String, &'static str) {
    if row.moment == "needs_you" {
        return ("#/agents/decisions".into(), "Decide in Hearthloom");
    }
    let id: String = row
        .agent
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    (
        format!("#/agents/{id}/messages"),
        if whole {
            "Open in Hearthloom"
        } else {
            "Open it in Hearthloom to read it"
        },
    )
}
