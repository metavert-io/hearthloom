//! KEYS OF ONE RUN: what a run on Antigravity is handed to reach
//! Hearthloom's own tools (agy_app.rs), instead of its agent's standing key
//! and its task's callback token.
//!
//! - Each is made for one run and one door: the record (`/mcp`) or the tool
//!   bridge (`/mcp/tools`). It opens nothing else: not the task's report,
//!   not governance, no other route.
//! - A record key STANDS FOR its agent's key: what it may do is read from
//!   that key at every request (`Store::api_key_claims`), and the agent's
//!   clearance, its stop and its limits hold as they do for the key itself.
//! - They live in memory only and are taken back at every end of the run:
//!   when `RunKeys` is dropped, and with the task's tokens
//!   (`super::revoke_tokens`).
//! - Each remembers whether it was ever used, so that a tool server the
//!   harness never connected to is said and not silent.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// What one key opens.
#[derive(Debug, Clone, PartialEq)]
pub enum Door {
    /// The record, as the API key with this id.
    Record { key_id: String },
    /// The tool bridge.
    Tools,
}

struct Key {
    task: String,
    door: Door,
    used: bool,
}

const PREFIX: &str = "hlr_";

fn keys() -> &'static Mutex<HashMap<String, Key>> {
    static KEYS: OnceLock<Mutex<HashMap<String, Key>>> = OnceLock::new();
    KEYS.get_or_init(Default::default)
}

fn held() -> std::sync::MutexGuard<'static, HashMap<String, Key>> {
    keys().lock().unwrap_or_else(|p| p.into_inner())
}

/// A word nobody can guess.
pub fn random_word() -> String {
    format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    )
}

/// Are two secrets the same, in a time that doesn't tell where they differ?
pub fn same(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            == 0
}

/// The keys of one run; dropping them takes them back.
#[derive(Default)]
pub struct RunKeys {
    /// Each with the name of the server it is for.
    made: Vec<(&'static str, String)>,
}

impl RunKeys {
    pub fn issue(&mut self, task: &str, server: &'static str, door: Door) -> String {
        let key = format!("{PREFIX}{}", random_word());
        held().insert(
            key.clone(),
            Key {
                task: task.to_string(),
                door,
                used: false,
            },
        );
        self.made.push((server, key.clone()));
        key
    }

    /// The servers whose key was never used.
    pub fn never_used(&self) -> Vec<&'static str> {
        let held = held();
        self.made
            .iter()
            .filter(|(_, key)| !held.get(key).is_some_and(|k| k.used))
            .map(|(server, _)| *server)
            .collect()
    }
}

impl Drop for RunKeys {
    fn drop(&mut self) {
        let mut held = held();
        for (_, key) in &self.made {
            held.remove(key);
        }
    }
}

/// Take back every key of a task's run.
pub fn revoke(task: &str) {
    held().retain(|_, key| key.task != task);
}

/// Is this word shaped like one of these keys? (No API key and no access
/// token is.)
pub fn looks_like(token: &str) -> bool {
    token.starts_with(PREFIX)
}

fn find(token: &str) -> Option<(String, Door)> {
    let mut held = held();
    let mut found = None;
    for (key, what) in held.iter_mut() {
        if same(key, token) {
            what.used = true;
            found = Some((what.task.clone(), what.door.clone()));
        }
    }
    found
}

/// The API key a record key stands for.
pub fn record(token: &str) -> Option<String> {
    match find(token)?.1 {
        Door::Record { key_id } => Some(key_id),
        Door::Tools => None,
    }
}

/// The task whose tools a key reaches.
pub fn tools(token: &str) -> Option<String> {
    match find(token)? {
        (task, Door::Tools) => Some(task),
        _ => None,
    }
}
