//! SENDING what agents told the owner. One loop on the node that hosts a
//! channel, one message at a time, oldest first, about one a second.
//!
//! Right before each: the channel is read again, the hours are asked, the
//! place's readers (`theirs_alone`), and what this channel may be shown of
//! the line NOW (`agent_log::shown`, THE decision; nothing is judged here).
//! Words it may not have go as a line and a link. A line of the vault goes
//! not at all.
//!
//! AT LEAST ONCE. A row is marked `sending` before the request. When the
//! answer is lost, or the node stops in between, the message is looked for
//! by its key before it is sent again. Only if the provider doesn't show it
//! though it arrived could it come twice.
//!
//! A failure of the provider's holds the whole channel, so messages keep
//! their order; one the provider refuses fails alone. What couldn't be sent
//! for `CHANNEL_WAIT_HOURS` is given up, and says why.

use std::time::{Duration, Instant};

use anyhow::Result;
use hearthloom_core::store::{
    AgentLogRow, MessagingChannel, OutboxRow, Sent, CHANNEL_WAIT_HOURS, LOG_NOTE,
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
/// Between looks at what only the owner can put right.
const LOOK_AGAIN: Duration = Duration::from_secs(300);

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
    Stop,
    Hold(Duration),
}

/// Send what is due, in every channel this node hosts.
pub(super) async fn tick(state: &AppState) -> Result<()> {
    let rt = runtime(state);
    let me = here(state);
    for c in state.store.channels()? {
        if c.host != me || c.closed {
            // another node took it over: this one must be able to send no more
            if sealed_path(state, &c.id).exists() {
                super::forget_tokens(state, &c.id)?;
            }
            continue;
        }
        let Ok(adapter) = rt.adapter(&c.id) else {
            continue;
        };
        state.store.outbox_fill(&c.id, &me)?;
        if !c.sends() || rt.held(&c.id) {
            continue;
        }
        let (st, id) = (state.clone(), c.id.clone());
        let Some(tokens) = tokio::task::spawn_blocking(move || tokens_of(&st, &id)).await? else {
            state.store.channel_problem(
                &c.id,
                &me,
                Some("this node no longer has the tokens: connect it again"),
            )?;
            rt.hold(&c.id, LOOK_AGAIN);
            continue;
        };
        // a bound, so that one channel can't keep the others waiting
        for _ in 0..50 {
            match one(state, &rt, adapter.as_ref(), &tokens, &c.id).await? {
                Then::Next => tokio::time::sleep(rt.pace).await,
                Then::Stop => break,
                Then::Hold(time) => {
                    rt.hold(&c.id, time);
                    break;
                }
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
    let Some(row) = store.outbox_next(id)? else {
        return Ok(Then::Stop);
    };
    let person = c.person.as_deref().unwrap_or("");
    let place = c.place_of(&row.agent).id.clone();
    let key = key_of(&row);
    let given_up = older_than(&row.queued_at, chrono::Duration::hours(CHANNEL_WAIT_HOURS));

    if row.state == "sending" {
        // it may have arrived: look for it where it was sent
        let there = row.place.clone().unwrap_or_default();
        let root = store.outbox_root(id, &there, &row.thread)?;
        let since = chrono::DateTime::parse_from_rfc3339(&row.updated_at)
            .map_or(0, |t| t.timestamp() - 300);
        return match adapter
            .find(tokens, &there, root.as_deref(), &key, since)
            .await
        {
            Ok(Some(receipt)) => {
                store.outbox_settle(&row, &Sent::Yes { root: receipt.root })?;
                store.channel_problem(id, &me, None)?;
                Ok(Then::Next)
            }
            Ok(None) if row.attempts >= TRIES => {
                let why = format!("{} failed on it {TRIES} times", adapter.name());
                store.outbox_settle(&row, &Sent::Never(why))?;
                Ok(Then::Next)
            }
            Ok(None) => {
                let why = format!("{} didn't take it: trying again", adapter.name());
                let next_at = after(Duration::ZERO);
                store.outbox_settle(&row, &Sent::Later { why, next_at })?;
                Ok(Then::Next)
            }
            // it was in a place or a thread that is gone
            Err(Fault::Thread | Fault::Place(_)) => {
                let why = "it isn't known whether it arrived".to_string();
                store.outbox_settle(&row, &Sent::Never(why))?;
                Ok(Then::Next)
            }
            Err(_) if given_up => {
                let why = "it isn't known whether it arrived".to_string();
                store.outbox_settle(&row, &Sent::Never(why))?;
                Ok(Then::Next)
            }
            Err(fault) => {
                let next_at = after(Duration::ZERO);
                store.outbox_settle(&row, &Sent::Unknown { next_at })?;
                trouble(state, &c, &row, &fault)
            }
        };
    }
    if given_up {
        let why = row.why.clone().or(c.problem.map(|p| p.why));
        store.outbox_settle(
            &row,
            &Sent::Never(match why {
                Some(why) => format!("it couldn't be sent for a day: {why}"),
                None => "it couldn't be sent for a day".into(),
            }),
        )?;
        return Ok(Then::Next);
    }

    let known = (id.to_string(), place.clone());
    let fresh = |t: &Instant| t.elapsed() < AUDIENCE_FOR;
    let seen = rt.audience.lock().unwrap().get(&known).is_some_and(fresh);
    if !seen {
        let wrong = match adapter.audience(tokens, &place).await {
            Ok(audience) => theirs_alone(&audience, person, &c.bot)
                .err()
                .map(|e| Fault::Place(format!("{e:#}"))),
            Err(fault) => Some(fault),
        };
        if let Some(fault) = wrong {
            return later(state, &c, &row, &fault);
        }
        rt.audience.lock().unwrap().insert(known, Instant::now());
    }

    let (st, channel, line) = (state.clone(), c.clone(), row.line.clone());
    let said = crate::scoped::spawn_blocking(move || say(&st, &channel, &line)).await??;
    let mut message = match said {
        Say::This(message) => *message,
        Say::Nothing(why) => {
            store.outbox_settle(&row, &Sent::Kept(why.into()))?;
            return Ok(Then::Next);
        }
        Say::NotYet if older_than(&row.queued_at, chrono::Duration::minutes(DECIDE_MINUTES)) => {
            let why = "it is in your vault, or its report isn't here";
            store.outbox_settle(&row, &Sent::Kept(why.into()))?;
            return Ok(Then::Next);
        }
        Say::NotYet => {
            let next_at = after(Duration::from_secs(20));
            store.outbox_settle(&row, &Sent::Deciding { next_at })?;
            return Ok(Then::Next);
        }
    };
    message.key = key;
    if !store.outbox_take(&row, &c, &place)? {
        // something changed since: look at all of it again
        return Ok(Then::Hold(Duration::ZERO));
    }
    let root = store.outbox_root(id, &place, &row.thread)?;
    match adapter
        .send(tokens, &place, root.as_deref(), &message)
        .await
    {
        Ok(receipt) => {
            store.outbox_settle(&row, &Sent::Yes { root: receipt.root })?;
            store.channel_problem(id, &me, None)?;
            crate::bus::touch(state, "operational.changed");
            Ok(Then::Next)
        }
        Err(Fault::Message(why)) => {
            store.outbox_settle(&row, &Sent::Never(why))?;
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
            let next_at = after(Duration::from_secs(5));
            store.outbox_settle(&row, &Sent::Unknown { next_at })?;
            trouble(state, &c, &row, &fault)
        }
        Err(fault) => {
            // the audience may be what changed
            rt.audience.lock().unwrap().clear();
            later(state, &c, &row, &fault)
        }
    }
}

/// Nothing arrived: it waits, and so does the channel.
fn later(state: &AppState, c: &MessagingChannel, row: &OutboxRow, fault: &Fault) -> Result<Then> {
    let then = trouble(state, c, row, fault)?;
    state.store.outbox_settle(
        row,
        &Sent::Later {
            why: fault.why(),
            // the hold is in memory: a restart asks sooner, at worst
            next_at: match fault {
                Fault::Busy(time) => after(*time),
                _ => after(Duration::ZERO),
            },
        },
    )?;
    Ok(then)
}

/// How long the channel waits after this, and what the owner is told.
fn trouble(state: &AppState, c: &MessagingChannel, row: &OutboxRow, fault: &Fault) -> Result<Then> {
    let mut step = BACK_OFF[(row.attempts.max(0) as usize).min(BACK_OFF.len() - 1)];
    // one that never got as far as being tried
    if older_than(&row.queued_at, chrono::Duration::minutes(10)) {
        step = step.max(120);
    }
    let lasting = row.attempts >= 1 || older_than(&row.queued_at, chrono::Duration::minutes(1));
    let (time, tell) = match fault {
        Fault::Busy(time) => (*time, false),
        Fault::Place(_) | Fault::Account(_) => (LOOK_AGAIN, true),
        _ => (Duration::from_secs(step), lasting),
    };
    if tell {
        let me = here(state);
        if state
            .store
            .channel_problem(&c.id, &me, Some(&fault.why()))?
        {
            tracing::warn!("channel {}: {}", c.id, fault.why());
            crate::bus::touch(state, "operational.changed");
        }
    }
    Ok(Then::Hold(time))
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
