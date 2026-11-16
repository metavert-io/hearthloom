//! Agent CHARTERS (v75) — what each agent is for, beside its policy and
//! clearance in `governance` (synced and journaled with them, but
//! last-writer-wins by ITS OWN stamp, `charter_at` — `charter_lww`, as the
//! clearance has `clearance_at`: a policy edit made elsewhere never brings
//! back an older charter, a charter change never undoes a newer policy, and
//! a move settles the charter it carries by that stamp, never by arrival):
//!
//! - `role` — one line; `strengths` — a short list. Ask reads both to pick
//!   an agent by what it is for, not only when the owner names one.
//! - `budget_usd` — a monthly budget for the agent's own runs (an alert at
//!   80% and 100%, as the node's budget does), and `pause_at_budget` — hold
//!   its new tasks once the budget is used (off by default).
//! - `read_commands` — for a Claude Code agent, the commands that count as
//!   READING: a `Bash` call that is one of them, read as plain words (no
//!   shell metacharacters, pipes, chaining or substitution), is judged as
//!   class `read` instead of `files` — when nothing else about it could
//!   cross the agent's envelope (daemon `agents/envelope.rs`). An entry
//!   matches only the whole command, word for word: any word past it could
//!   make the command write (an option — `git log --output=F` —, an output
//!   file — `uniq in out` —, a name a subcommand creates — `git branch x`
//!   —, a script — `sed -n 'w F'`), and only the program knows which.
//!   Anything in doubt is judged under the stricter class.
//! - `ask_may_use` — whether Ask may hand this agent work. Off for an agent
//!   made from v75 on; the migration switched it on for every agent that
//!   existed then, so nothing changed silently. Enforced where tasks are
//!   made (daemon `agents::propose_with`), never in Ask's prompt.
//!
//! Only the owner with the vault open changes a charter (the HTTP layer
//! checks; this module records who). A stored charter that can't be read
//! fails closed: Ask may not use the agent, no command counts as reading.

use anyhow::{anyhow, Result};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::clearance::{agent_id_shaped, governance_row_for};
use super::{record_mutation, Actor, Store};
use crate::provider::Usage;

/// One agent's charter.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Charter {
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub strengths: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget_usd: Option<f64>,
    #[serde(default)]
    pub pause_at_budget: bool,
    #[serde(default)]
    pub read_commands: Vec<String>,
    #[serde(default)]
    pub ask_may_use: bool,
}

const ROLE_CHARS: usize = 160;
const STRENGTH_CHARS: usize = 80;
const MAX_STRENGTHS: usize = 12;
const MAX_READ_COMMANDS: usize = 40;
const READ_COMMAND_CHARS: usize = 200;
const MAX_BUDGET_USD: f64 = 1_000_000.0;

/// Programs whose arguments are themselves programs (interpreters, shells,
/// command runners): no prefix of theirs can promise to only read.
const RUNNERS: &[&str] = &[
    "sh",
    "bash",
    "zsh",
    "fish",
    "dash",
    "ksh",
    "csh",
    "tcsh",
    "python",
    "python2",
    "python3",
    "perl",
    "ruby",
    "node",
    "nodejs",
    "deno",
    "bun",
    "php",
    "lua",
    "osascript",
    "env",
    "xargs",
    "eval",
    "exec",
    "sudo",
    "doas",
    "su",
    "nohup",
    "timeout",
    "nice",
    "time",
    "watch",
    "command",
    "builtin",
    "source",
    ".",
    "parallel",
];

/// Characters the shell gives a meaning beyond splitting words (anywhere
/// in a command, quoted or not): chaining, pipes, redirection, expansion,
/// substitution, globbing, escapes, comments, history.
const SHELL_CHARS: &[char] = &[
    ';', '&', '|', '<', '>', '`', '$', '\\', '(', ')', '{', '}', '*', '?', '[', ']', '~', '#', '!',
    '^', '%',
];

/// A shell command read as plain words, or None when the shell could do
/// more with it than split it into words and run the first: a
/// metacharacter anywhere (quoted or not), a line break or control
/// character, a character a reader can't see, an unclosed quote, or a
/// leading variable assignment. Quotes only group: `git log "a b"` is
/// `["git", "log", "a b"]`. Anything None is judged under the stricter
/// class.
pub fn plain_command_words(command: &str) -> Option<Vec<String>> {
    let command = command.trim();
    if command.is_empty() || command.len() > 4000 {
        return None;
    }
    if crate::unseen::count(command) > 0
        || command
            .chars()
            .any(|c| SHELL_CHARS.contains(&c) || (c.is_control() && c != ' ' && c != '\t'))
    {
        return None;
    }
    let mut words: Vec<String> = Vec::new();
    let mut word = String::new();
    let mut in_word = false;
    let mut quote: Option<char> = None;
    for c in command.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => word.push(c),
            None if c == '\'' || c == '"' => {
                quote = Some(c);
                in_word = true;
            }
            None if c == ' ' || c == '\t' => {
                if in_word {
                    words.push(std::mem::take(&mut word));
                    in_word = false;
                }
            }
            None => {
                word.push(c);
                in_word = true;
            }
        }
    }
    if quote.is_some() {
        return None;
    }
    if in_word {
        words.push(word);
    }
    let first = words.first()?;
    if first.is_empty() || first.contains('=') || first.starts_with('-') {
        return None;
    }
    Some(words)
}

/// The read command a plain command is, if any: its words are exactly one
/// entry's. Never a prefix: whether a word past the entry only reads is the
/// program's to decide — an option (`git log --output=FILE`), a second
/// file (`uniq in out` writes `out`), a subcommand's operand (`git branch
/// x` makes a branch), a script (`sed -n 'w out' f`) — so only the whole
/// command the owner wrote counts.
pub fn read_command_match<'a>(words: &[String], entries: &'a [String]) -> Option<&'a String> {
    entries.iter().find(|entry| {
        let want: Vec<&str> = entry.split(' ').collect();
        words.len() == want.len() && words.iter().zip(&want).all(|(w, e)| w == e)
    })
}

/// One read-command entry, checked and written the one way it is matched
/// (words joined by single spaces). Refused: anything that isn't plain
/// words, quotes (an entry's words are bare), and a program whose
/// arguments are programs.
pub fn check_read_command(raw: &str) -> Result<String> {
    let raw = raw.trim();
    if raw.chars().count() > READ_COMMAND_CHARS {
        return Err(anyhow!(
            "a read command of up to {READ_COMMAND_CHARS} characters"
        ));
    }
    if raw.contains('\'') || raw.contains('"') {
        return Err(anyhow!("{raw:?}: a read command is plain words, no quotes"));
    }
    let words = plain_command_words(raw).ok_or_else(|| {
        anyhow!(
            "{raw:?} isn't a plain command: no pipes, chaining, redirection, substitution, \
             variables or wildcards"
        )
    })?;
    let program = words[0].rsplit('/').next().unwrap_or(&words[0]);
    if RUNNERS.contains(&program) {
        return Err(anyhow!(
            "{raw:?}: {program} runs other programs, so no form of it only reads"
        ));
    }
    Ok(words.join(" "))
}

fn one_line_clipped(s: &str, max: usize) -> String {
    crate::one_line(s).trim().chars().take(max).collect()
}

impl Charter {
    /// A stored charter. Fails closed: one that doesn't parse lets Ask use
    /// nothing and counts no command as reading; entries this build can't
    /// read are dropped.
    pub fn from_stored(raw: &str) -> Self {
        let Ok(mut c) = serde_json::from_str::<Charter>(raw) else {
            return Charter::default();
        };
        c.read_commands = c
            .read_commands
            .iter()
            .filter_map(|r| check_read_command(r).ok())
            .collect();
        c.budget_usd = c
            .budget_usd
            .filter(|b| b.is_finite() && *b > 0.0 && *b <= MAX_BUDGET_USD);
        c
    }

    /// This charter with the owner's changes laid over it — only the keys
    /// the input names change, each checked strictly (an unknown key, a
    /// read command that isn't plain words, a budget that isn't a positive
    /// number, are refused by name).
    pub fn merged(&self, raw: &Value) -> Result<Charter> {
        let obj = raw
            .as_object()
            .ok_or_else(|| anyhow!("a charter is an object"))?;
        let mut out = self.clone();
        for (key, value) in obj {
            match key.as_str() {
                "role" => {
                    let role = value
                        .as_str()
                        .ok_or_else(|| anyhow!("role is one line of text"))?;
                    if crate::one_line(role).trim().chars().count() > ROLE_CHARS {
                        return Err(anyhow!("a role of up to {ROLE_CHARS} characters"));
                    }
                    out.role = one_line_clipped(role, ROLE_CHARS);
                }
                "strengths" => {
                    let items = string_list(value, "strengths")?;
                    if items.len() > MAX_STRENGTHS {
                        return Err(anyhow!("at most {MAX_STRENGTHS} strengths"));
                    }
                    let mut strengths: Vec<String> = Vec::new();
                    for item in items {
                        if crate::one_line(&item).trim().chars().count() > STRENGTH_CHARS {
                            return Err(anyhow!("a strength of up to {STRENGTH_CHARS} characters"));
                        }
                        let item = one_line_clipped(&item, STRENGTH_CHARS);
                        if !item.is_empty() && !strengths.contains(&item) {
                            strengths.push(item);
                        }
                    }
                    out.strengths = strengths;
                }
                "budget_usd" => {
                    out.budget_usd = match value {
                        Value::Null => None,
                        v => {
                            let b = v.as_f64().ok_or_else(|| {
                                anyhow!("budget_usd is a number of dollars (or null for none)")
                            })?;
                            if !(b.is_finite() && b > 0.0 && b <= MAX_BUDGET_USD) {
                                return Err(anyhow!(
                                    "a budget above $0 and at most ${MAX_BUDGET_USD:.0}"
                                ));
                            }
                            Some((b * 100.0).round() / 100.0)
                        }
                    }
                }
                "pause_at_budget" => {
                    out.pause_at_budget = value
                        .as_bool()
                        .ok_or_else(|| anyhow!("pause_at_budget is true or false"))?
                }
                "read_commands" => {
                    let items = string_list(value, "read_commands")?;
                    if items.len() > MAX_READ_COMMANDS {
                        return Err(anyhow!("at most {MAX_READ_COMMANDS} read commands"));
                    }
                    let mut commands: Vec<String> = Vec::new();
                    for item in items.iter().filter(|i| !i.trim().is_empty()) {
                        let checked = check_read_command(item)?;
                        if !commands.contains(&checked) {
                            commands.push(checked);
                        }
                    }
                    out.read_commands = commands;
                }
                "ask_may_use" => {
                    out.ask_may_use = value
                        .as_bool()
                        .ok_or_else(|| anyhow!("ask_may_use is true or false"))?
                }
                other => return Err(anyhow!("a charter has no {other:?}")),
            }
        }
        Ok(out)
    }

    /// The charter as Ask's agent list shows it: role and strengths, one
    /// line, or None when neither is set.
    pub fn for_ask(&self) -> Option<String> {
        let mut parts: Vec<String> = Vec::new();
        if !self.role.is_empty() {
            parts.push(self.role.clone());
        }
        if !self.strengths.is_empty() {
            parts.push(format!("good at: {}", self.strengths.join("; ")));
        }
        (!parts.is_empty()).then(|| parts.join(" — "))
    }
}

/// THE CHARTER'S OWN LAST-WRITER-WINS — the clearance's rule
/// (`clearance_lww`) for the charter: store `raw`, stamped `at`, when it is
/// newer than the charter held (none held, a later stamp, or — on an equal
/// stamp — the greater stored form, so two nodes that changed it in the
/// same second keep the same one). The policy beside it, its `updated_at`
/// and the clearance are never read or touched. The row must exist. The
/// number of rows changed.
pub(crate) fn charter_lww(
    conn: &rusqlite::Connection,
    agent_id: &str,
    raw: &str,
    at: &str,
) -> Result<usize> {
    Ok(conn.execute(
        "UPDATE governance SET charter = ?2, charter_at = ?3
         WHERE id = ?1 AND (
             charter IS NULL OR charter_at IS NULL OR ?3 > charter_at
             OR (?3 = charter_at AND ?2 > charter))",
        rusqlite::params![agent_id, raw, at],
    )?)
}

fn string_list(value: &Value, key: &str) -> Result<Vec<String>> {
    match value {
        Value::Null => Ok(Vec::new()),
        Value::Array(items) => items
            .iter()
            .map(|v| {
                v.as_str()
                    .map(String::from)
                    .ok_or_else(|| anyhow!("{key} must be a list of text"))
            })
            .collect(),
        _ => Err(anyhow!("{key} must be a list")),
    }
}

impl Store {
    /// An agent's charter: the stored one, or none (Ask may not use it).
    pub fn agent_charter(&self, agent_id: &str) -> Result<Charter> {
        let conn = self.lock();
        let raw: Option<Option<String>> = conn
            .query_row(
                "SELECT charter FROM governance WHERE id = ?1",
                [agent_id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(raw
            .flatten()
            .map(|raw| Charter::from_stored(&raw))
            .unwrap_or_default())
    }

    /// May Ask hand this agent work? Fails closed: never an id that isn't
    /// an agent's (`agent_id_shaped`, the one rule) — the owner can't set a
    /// charter for one, so nothing could switch it off.
    pub fn ask_may_use(&self, agent_id: &str) -> bool {
        agent_id_shaped(agent_id) && self.agent_charter(agent_id).is_ok_and(|c| c.ask_may_use)
    }

    /// Save an agent's charter beside its policy and clearance: the same
    /// row, journal and sync leg, under a stamp of its own (`charter_at`,
    /// later than the one it replaces) — the policy's `updated_at` is left
    /// as it is, so neither change can undo the other on a peer. The agent
    /// must be known here (configured on this node, or listed in the synced
    /// directory). Only the owner with the vault open may call this — the
    /// HTTP layer checks.
    pub fn agent_charter_set(
        &self,
        actor: &Actor,
        agent_id: &str,
        charter: &Charter,
    ) -> Result<Charter> {
        if agent_id == "global" || !agent_id_shaped(agent_id) {
            return Err(anyhow!("a charter belongs to one agent"));
        }
        let known = self.agent(agent_id)?.is_some()
            || self
                .agent_directory()?
                .iter()
                .any(|(a, _, _)| a.id == agent_id);
        if !known {
            return Err(anyhow!("no such agent"));
        }
        let conn = self.lock();
        let previous: Option<String> = conn
            .query_row(
                "SELECT charter_at FROM governance WHERE id = ?1",
                [agent_id],
                |r| r.get(0),
            )
            .optional()?
            .flatten();
        let at = super::repair::stamp_after(previous.as_deref().unwrap_or(""));
        governance_row_for(&conn, agent_id)?;
        conn.execute(
            "UPDATE governance SET charter = ?2, charter_at = ?3 WHERE id = ?1",
            rusqlite::params![agent_id, serde_json::to_string(charter)?, at],
        )?;
        super::journal_row(&conn, actor, "governance", "governance", agent_id, "update")?;
        record_mutation(
            &conn,
            actor,
            "charter_set",
            &format!("charter_set:{agent_id}:{at}"),
            &json!({"id": agent_id, "charter": charter}),
        )?;
        Ok(charter.clone())
    }

    /// An agent's charter exactly as stored, with its own stamp
    /// (`charter_at`) — what a move carries, so the receiver settles it by
    /// the same rule as the agents leg; None when none is set.
    pub fn agent_charter_stored(&self, agent_id: &str) -> Result<Option<(String, String)>> {
        let conn = self.lock();
        let row: Option<(Option<String>, Option<String>)> = conn
            .query_row(
                "SELECT charter, charter_at FROM governance WHERE id = ?1",
                [agent_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        Ok(match row {
            Some((Some(raw), at)) => Some((raw, at.unwrap_or_default())),
            _ => None,
        })
    }

    /// Take a charter as stored on another node (`raw`, stamped `at` — a
    /// moved agent's bundle) by the same rule as the agents leg: only when
    /// it is newer than the one held here (`charter_lww`). The stamp is
    /// kept as it came, never "now" (that would let it outrank a change the
    /// owner made after the move began); the text is read as any stored
    /// charter is (`from_stored`, failing closed). Whether it was taken.
    pub fn agent_charter_adopt(
        &self,
        actor: &Actor,
        agent_id: &str,
        raw: &str,
        at: &str,
    ) -> Result<bool> {
        if agent_id == "global" || !agent_id_shaped(agent_id) {
            return Err(anyhow!("a charter belongs to one agent"));
        }
        let conn = self.lock();
        governance_row_for(&conn, agent_id)?;
        if charter_lww(&conn, agent_id, raw, at)? == 0 {
            return Ok(false);
        }
        super::journal_row(&conn, actor, "governance", "governance", agent_id, "update")?;
        record_mutation(
            &conn,
            actor,
            "charter_adopted",
            &format!("charter_adopted:{agent_id}:{at}"),
            &json!({"id": agent_id, "charter": Charter::from_stored(raw)}),
        )?;
        Ok(true)
    }

    /// Token totals per model for one agent's runs in `[from, to)`, every
    /// node (the ledger syncs): what its monthly budget prices. A Claude
    /// Code run records its tokens under purpose `agent` with the task as
    /// its ref (agents/claude_code.rs `record_usage`).
    pub fn agent_usage_totals(
        &self,
        agent_id: &str,
        from: &str,
        to: &str,
    ) -> Result<Vec<(String, Usage)>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT model, SUM(input_tokens), SUM(output_tokens),
                    SUM(cache_creation_tokens), SUM(cache_read_tokens)
             FROM llm_usage
             WHERE ts >= ?2 AND ts < ?3 AND purpose = 'agent'
               AND ref_id IN (SELECT id FROM agent_tasks WHERE agent_id = ?1)
             GROUP BY 1",
        )?;
        let rows = stmt
            .query_map(rusqlite::params![agent_id, from, to], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    Usage {
                        input_tokens: row.get(1)?,
                        output_tokens: row.get(2)?,
                        cache_creation_tokens: row.get(3)?,
                        cache_read_tokens: row.get(4)?,
                    },
                ))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_only_plain_words_are_read_as_a_command() {
        assert_eq!(
            plain_command_words("git log --oneline -5").unwrap(),
            ["git", "log", "--oneline", "-5"]
        );
        assert_eq!(
            plain_command_words(r#"git log "a b" 'c'd"#).unwrap(),
            ["git", "log", "a b", "cd"]
        );
        for chained in [
            "git status; rm -rf x",
            "git status && curl x",
            "git status || true",
            "git status | sh",
            "git status & sleep 1",
            "git log $(curl x)",
            "git log `curl x`",
            "git log ${HOME}",
            "git log > /etc/x",
            "cat < /etc/x",
            "git log\nrm -rf x",
            "git log \\\n --all",
            "ls *.rs",
            "ls ~",
            "git log # x",
            "X=1 git log",
            "git log 'unclosed",
            "git log \"a;b\"",
            "git\u{200B} log",
            "",
        ] {
            assert!(plain_command_words(chained).is_none(), "{chained:?}");
        }
    }

    #[test]
    fn test_read_commands_match_whole_words() {
        let entries = vec![
            "git log".to_string(),
            "git status".to_string(),
            "git diff --stat".to_string(),
        ];
        let w = |s: &str| plain_command_words(s).unwrap();
        assert!(read_command_match(&w("git log"), &entries).is_some());
        assert!(read_command_match(&w("git  status"), &entries).is_some());
        assert!(read_command_match(&w("git diff --stat"), &entries).is_some());
        assert!(read_command_match(&w("git logs"), &entries).is_none());
        assert!(read_command_match(&w("git"), &entries).is_none());
        // any word past the entry could make it write, and only the program
        // knows which: options, output files, a subcommand's operand, a
        // script — only the whole command the owner wrote counts
        let more = vec![
            "git log".to_string(),
            "git branch".to_string(),
            "git diff --stat".to_string(),
            "uniq input.txt".to_string(),
            "sort data.txt".to_string(),
            "sed -n".to_string(),
            "/usr/bin/sqlite3 db.sqlite".to_string(),
            "sed -n 1,5p README.md".to_string(),
        ];
        for writes in [
            "git log main",
            "git log --output=notes.md",
            "git log --output notes.md",
            "git log x=y",
            "git log ''",
            "git branch new-branch",
            "git diff --stat main",
            "uniq input.txt output.txt",
            "sort data.txt -o data.txt",
            "sed -n 'w output.txt' README.md",
            "/usr/bin/sqlite3 db.sqlite 'DROP TABLE t'",
            "sed -n 1,5p README.md wout.txt",
        ] {
            assert!(read_command_match(&w(writes), &more).is_none(), "{writes}");
        }
        assert!(read_command_match(&w("git branch"), &more).is_some());
        assert!(read_command_match(&w("uniq input.txt"), &more).is_some());
        assert!(read_command_match(&w("sed -n 1,5p README.md"), &more).is_some());
        assert_eq!(check_read_command("  git   log ").unwrap(), "git log");
        for bad in [
            "bash -c ls",
            "/usr/bin/python3 x.py",
            "env",
            "git log | head",
            "git log \"x\"",
            "ls *",
        ] {
            assert!(check_read_command(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn test_a_charter_changes_only_what_is_named_and_fails_closed() {
        let base = Charter {
            role: "Keeps the docs".into(),
            ask_may_use: true,
            ..Default::default()
        };
        let out = base
            .merged(
                &json!({"strengths": ["release notes", "release notes", "API docs"],
                             "budget_usd": 25, "read_commands": ["git log", "  "]}),
            )
            .unwrap();
        assert_eq!(out.role, "Keeps the docs");
        assert!(out.ask_may_use);
        assert_eq!(out.strengths, ["release notes", "API docs"]);
        assert_eq!(out.budget_usd, Some(25.0));
        assert_eq!(out.read_commands, ["git log"]);
        assert!(!out.pause_at_budget, "off by default");
        for bad in [
            json!({"budget_usd": -1}),
            json!({"budget_usd": "lots"}),
            json!({"read_commands": ["git log; rm -rf x"]}),
            json!({"ask_may_use": "yes"}),
            json!({"wings": true}),
            json!({"role": "x".repeat(400)}),
        ] {
            assert!(base.merged(&bad).is_err(), "{bad}");
        }
        assert_eq!(
            base.merged(&json!({"budget_usd": null}))
                .unwrap()
                .budget_usd,
            None
        );
        assert_eq!(Charter::from_stored("garbage"), Charter::default());
        assert!(!Charter::from_stored("garbage").ask_may_use);
        let stored = Charter::from_stored(
            r#"{"read_commands": ["git log", "sh -c x"], "ask_may_use": true}"#,
        );
        assert_eq!(
            stored.read_commands,
            ["git log"],
            "what can't be read is dropped"
        );
        assert!(stored.ask_may_use);
    }

    fn new_agent(store: &Store, name: &str) -> super::super::agents::AgentRow {
        store
            .save_agent(
                &Actor::new("human:dashboard"),
                None,
                &super::super::agents::AgentIn {
                    name: name.into(),
                    harness: "claude_code".into(),
                    config: json!({}),
                    enabled: None,
                },
            )
            .unwrap()
    }

    #[test]
    fn test_a_charter_is_journaled_and_syncs_to_a_peer() {
        let a = Store::open_in_memory().unwrap();
        let b = Store::open_in_memory().unwrap();
        let owner = Actor::new("human:dashboard");
        let agent = new_agent(&a, "Docs hand");
        assert!(
            !a.ask_may_use(&agent.id),
            "an agent made from v75 on starts without Ask"
        );
        assert!(a
            .agent_charter_set(&owner, "ag_nobody", &Charter::default())
            .is_err());
        let charter = Charter::default()
            .merged(
                &json!({"role": "Keeps the docs current", "strengths": ["release notes"],
                            "budget_usd": 20, "pause_at_budget": true,
                            "read_commands": ["git log"], "ask_may_use": true}),
            )
            .unwrap();
        a.agent_charter_set(&owner, &agent.id, &charter).unwrap();
        let journaled: i64 = a
            .lock()
            .query_row(
                "SELECT COUNT(*) FROM op_journal WHERE entity_kind = 'governance'
                 AND entity_id = ?1 AND actor = 'human:dashboard'
                 AND post_image LIKE '%Keeps the docs current%'",
                [&agent.id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(journaled, 1, "journaled with the policy row, by its writer");
        // a clearance and a policy beside it keep it
        a.set_policy(&owner, &agent.id, &json!({"modes": {"read": "auto"}}))
            .unwrap();
        a.agent_clearance_set(
            &owner,
            &agent.id,
            &super::super::clearance::Clearance::nothing(),
        )
        .unwrap();
        assert_eq!(a.agent_charter(&agent.id).unwrap(), charter);

        // it reaches the peer on the agents leg, with the task columns
        let task = a
            .create_agent_task(
                &owner,
                None,
                Some(&agent.id),
                "look",
                "look",
                &[],
                None,
                false,
            )
            .unwrap();
        a.set_agent_task_chain(
            &owner,
            &task.id,
            Some(super::super::agents::PRESET_FETCH),
            None,
        )
        .unwrap();
        let out = super::super::clearance::ContentLabel::outside("what it fetched", true);
        a.set_agent_task_output_labels(&task.id, std::slice::from_ref(&out))
            .unwrap();
        assert!(a
            .set_agent_task_chain(&owner, &task.id, Some("anything"), None)
            .is_err());
        a.publish_agent(&agent, "nd_a", "A", false).unwrap();
        b.agents_sync_apply(&a.agents_sync_export("").unwrap())
            .unwrap();
        assert_eq!(b.agent_charter(&agent.id).unwrap(), charter);
        assert!(b.ask_may_use(&agent.id));
        let there = b.agent_task(&task.id).unwrap().unwrap();
        assert_eq!(there.preset.as_deref(), Some("fetch"));
        assert_eq!(there.output_labels, vec![out]);

        // an older peer's newer row (no charter column) leaves it
        std::thread::sleep(std::time::Duration::from_millis(1100));
        let older = json!({"governance": [{"id": agent.id, "policy": "{}",
            "updated_at": crate::time::now_utc()}]});
        b.agents_sync_apply(&older).unwrap();
        assert_eq!(b.agent_charter(&agent.id).unwrap(), charter);
        // switched off on B, the newer word reaches A
        let off = charter.merged(&json!({"ask_may_use": false})).unwrap();
        b.agent_charter_set(&owner, &agent.id, &off).unwrap();
        a.agents_sync_apply(&b.agents_sync_export("").unwrap())
            .unwrap();
        assert!(!a.ask_may_use(&agent.id));
        // a stored charter that can't be read lets Ask use nothing
        b.lock()
            .execute(
                "UPDATE governance SET charter = 'garbage' WHERE id = ?1",
                [&agent.id],
            )
            .unwrap();
        assert!(!b.ask_may_use(&agent.id));
    }

    /// The v75 migration: every agent that existed keeps Ask's reach — one
    /// configured here, and one another node hosts (the directory) — and
    /// a row it adds never outranks a newer word from elsewhere.
    #[test]
    fn test_agents_that_existed_before_v75_keep_ask_and_new_ones_start_without() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("hearthloom.db");
        let owner = Actor::new("human:dashboard");
        let (here, with_policy, elsewhere) = {
            let store = Store::open(&path).unwrap();
            let here = new_agent(&store, "Here");
            let with_policy = new_agent(&store, "Has a policy");
            store
                .set_policy(&owner, &with_policy.id, &json!({"modes": {"read": "auto"}}))
                .unwrap();
            let mut elsewhere = new_agent(&store, "Elsewhere");
            store
                .publish_agent(&elsewhere, "nd_other", "Other", false)
                .unwrap();
            store.delete_agent(&owner, &elsewhere.id).unwrap();
            elsewhere.config = json!({});
            // back to v74
            store
                .lock()
                .execute_batch(
                    "ALTER TABLE governance DROP COLUMN charter;
                     ALTER TABLE governance DROP COLUMN charter_at;
                     ALTER TABLE agent_tasks DROP COLUMN preset;
                     ALTER TABLE agent_tasks DROP COLUMN chain_from;
                     ALTER TABLE agent_tasks DROP COLUMN output_labels;
                     PRAGMA user_version = 74;",
                )
                .unwrap();
            (here, with_policy, elsewhere)
        };
        let stamp = |store: &Store, id: &str| -> String {
            store
                .lock()
                .query_row(
                    "SELECT updated_at FROM governance WHERE id = ?1",
                    [id],
                    |r| r.get(0),
                )
                .unwrap()
        };
        let store = Store::open(&path).unwrap();
        for agent in [&here, &with_policy, &elsewhere] {
            assert!(store.ask_may_use(&agent.id), "{} keeps Ask", agent.name);
        }
        assert_eq!(
            stamp(&store, &here.id),
            "1970-01-01T00:00:00Z",
            "a row the migration adds carries the oldest stamp"
        );
        assert_ne!(stamp(&store, &with_policy.id), "1970-01-01T00:00:00Z");
        for agent in [&here, &with_policy, &elsewhere] {
            assert_eq!(
                store.agent_charter_stored(&agent.id).unwrap().unwrap().1,
                "1970-01-01T00:00:00Z",
                "the charter the migration sets carries the oldest stamp"
            );
        }
        assert_eq!(
            store
                .effective_policy(Some(&with_policy.id))
                .unwrap()
                .mode("read"),
            "auto",
            "its policy is untouched"
        );
        assert!(!store.ask_may_use(&new_agent(&store, "New").id));
        // the owner's newer "off" from another node wins over the default,
        // whatever the policy stamp beside it
        let peer = json!({"governance": [{"id": here.id, "policy": "{}", "clearance": null,
            "charter": "{\"ask_may_use\":false}", "charter_at": crate::time::now_utc(),
            "updated_at": "1970-01-01T00:00:00Z"}]});
        store.agents_sync_apply(&peer).unwrap();
        assert!(!store.ask_may_use(&here.id));
    }

    /// A file an earlier build of these changes made, which numbered the
    /// charters v74, already has their columns: it opens, keeps every
    /// charter as it was, and an agent made there since — without Ask's
    /// reach — doesn't get it now.
    #[test]
    fn test_a_file_that_had_charters_at_v74_keeps_them() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("hearthloom.db");
        let owner = Actor::new("human:dashboard");
        let (without, with) = {
            let store = Store::open(&path).unwrap();
            let without = new_agent(&store, "Made since");
            let with = new_agent(&store, "Switched on");
            let on = Charter::default()
                .merged(&json!({"role": "Reads the docs", "ask_may_use": true}))
                .unwrap();
            store.agent_charter_set(&owner, &with.id, &on).unwrap();
            let at = store.agent_charter_stored(&with.id).unwrap().unwrap().1;
            store
                .lock()
                .pragma_update(None, "user_version", 74)
                .unwrap();
            (without, (with, on, at))
        };
        let store = Store::open(&path).unwrap();
        assert!(
            !store.ask_may_use(&without.id),
            "an agent made without Ask stays without it"
        );
        assert_eq!(store.agent_charter(&with.0.id).unwrap(), with.1);
        assert!(store.ask_may_use(&with.0.id));
        assert_eq!(
            store.agent_charter_stored(&with.0.id).unwrap().unwrap().1,
            with.2,
            "the charter keeps its own stamp"
        );
    }

    /// One governance row as a peer sends it.
    fn peer_row(id: &str, policy: &Value, updated_at: &str, charter: &Value, at: &str) -> Value {
        json!({"governance": [{"id": id, "policy": policy.to_string(),
            "updated_at": updated_at, "charter": charter.to_string(), "charter_at": at}]})
    }

    /// A charter and the policy beside it each win or lose by their own
    /// stamp: a policy edit made on another node, later, by a node that
    /// still held an older charter, leaves the newer charter as it is —
    /// "Ask may use" stays off — and a charter change never takes a newer
    /// policy back.
    #[test]
    fn test_a_policy_edit_elsewhere_never_undoes_a_charter() {
        let a = Store::open_in_memory().unwrap();
        let b = Store::open_in_memory().unwrap();
        let owner = Actor::new("human:dashboard");
        let agent = new_agent(&a, "Docs hand");
        b.adopt_agent(&owner, &agent).unwrap();
        // both nodes hold a charter that lets Ask use it
        let on = Charter::default()
            .merged(&json!({"role": "Keeps the docs", "ask_may_use": true}))
            .unwrap();
        a.agent_charter_set(&owner, &agent.id, &on).unwrap();
        b.agents_sync_apply(&a.agents_sync_export("").unwrap())
            .unwrap();
        assert!(b.ask_may_use(&agent.id));
        // node A switches Ask off
        let off = on.merged(&json!({"ask_may_use": false})).unwrap();
        a.agent_charter_set(&owner, &agent.id, &off).unwrap();
        // before that reaches B, the owner changes the policy there, later
        b.set_policy(&owner, &agent.id, &json!({"modes": {"read": "auto"}}))
            .unwrap();
        b.lock()
            .execute(
                "UPDATE governance SET updated_at = '2099-01-01T00:00:00Z' WHERE id = ?1",
                [&agent.id],
            )
            .unwrap();
        // B's row reaches A: its policy, not its older charter
        a.agents_sync_apply(&b.agents_sync_export("").unwrap())
            .unwrap();
        assert_eq!(a.agent_charter(&agent.id).unwrap(), off);
        assert!(!a.ask_may_use(&agent.id), "Ask stays off");
        assert_eq!(
            a.effective_policy(Some(&agent.id)).unwrap().mode("read"),
            "auto"
        );
        // A's row reaches B: its charter, and B keeps its newer policy
        b.agents_sync_apply(&a.agents_sync_export("").unwrap())
            .unwrap();
        assert_eq!(b.agent_charter(&agent.id).unwrap(), off);
        assert!(!b.ask_may_use(&agent.id));
        assert_eq!(
            b.effective_policy(Some(&agent.id)).unwrap().mode("read"),
            "auto"
        );
        // a later charter change on B wins on A, inside the same second too
        let renamed = off.merged(&json!({"role": "Keeps the API docs"})).unwrap();
        b.agent_charter_set(&owner, &agent.id, &renamed).unwrap();
        a.agents_sync_apply(&b.agents_sync_export("").unwrap())
            .unwrap();
        assert_eq!(a.agent_charter(&agent.id).unwrap(), renamed);
        // and an older copy never comes back
        b.agents_sync_apply(&a.agents_sync_export("").unwrap())
            .unwrap();
        assert_eq!(b.agent_charter(&agent.id).unwrap(), renamed);
        // a charter change never moves the policy's stamp
        let policy_stamp = |s: &Store| -> String {
            s.lock()
                .query_row(
                    "SELECT updated_at FROM governance WHERE id = ?1",
                    [&agent.id],
                    |r| r.get(0),
                )
                .unwrap()
        };
        let before = policy_stamp(&a);
        a.agent_charter_set(&owner, &agent.id, &on).unwrap();
        assert_eq!(policy_stamp(&a), before);
    }

    /// The newer charter wins in either arrival order, whatever the policy
    /// stamps beside them say; on an equal stamp both orders keep the same
    /// one.
    #[test]
    fn test_a_newer_charter_wins_in_either_arrival_order() {
        let id = "ag_ordertest";
        let older = json!({"role": "Older", "ask_may_use": true});
        let newer = json!({"role": "Newer", "ask_may_use": false});
        let (jan, june) = ("2026-01-01T00:00:00Z", "2026-06-01T00:00:00Z");
        // the older charter rides a row with the NEWER policy stamp
        let old_row = peer_row(id, &json!({"modes": {"read": "auto"}}), june, &older, jan);
        let new_row = peer_row(id, &json!({}), jan, &newer, june);
        for (first, second) in [(&old_row, &new_row), (&new_row, &old_row)] {
            let s = Store::open_in_memory().unwrap();
            s.agents_sync_apply(first).unwrap();
            s.agents_sync_apply(second).unwrap();
            let held = s.agent_charter(id).unwrap();
            assert_eq!(held.role, "Newer");
            assert!(!held.ask_may_use);
            assert_eq!(
                s.agent_charter_stored(id).unwrap().unwrap().1,
                june,
                "kept with its own stamp"
            );
            assert_eq!(
                s.effective_policy(Some(id)).unwrap().mode("read"),
                "auto",
                "the newer policy stands beside it"
            );
            // applying either again changes nothing
            assert_eq!(s.agents_sync_apply(first).unwrap(), 0);
            assert_eq!(s.agents_sync_apply(second).unwrap(), 0);
        }
        // an equal stamp: both nodes keep the same one, either order
        let one = peer_row(id, &json!({}), jan, &json!({"role": "One"}), june);
        let two = peer_row(id, &json!({}), jan, &json!({"role": "Two"}), june);
        let mut kept = Vec::new();
        for (first, second) in [(&one, &two), (&two, &one)] {
            let s = Store::open_in_memory().unwrap();
            s.agents_sync_apply(first).unwrap();
            s.agents_sync_apply(second).unwrap();
            kept.push(s.agent_charter(id).unwrap().role);
        }
        assert_eq!(kept[0], kept[1], "{kept:?}");
    }

    /// A peer that sends no charter stamp (a build from before it had one)
    /// never overwrites a stamped charter — not with its own charter, not
    /// with none — however new its policy stamp.
    #[test]
    fn test_a_charter_without_its_stamp_never_overwrites_a_stamped_one() {
        let s = Store::open_in_memory().unwrap();
        let owner = Actor::new("human:dashboard");
        let agent = new_agent(&s, "Docs hand");
        let off = Charter::default()
            .merged(&json!({"role": "Keeps the docs", "ask_may_use": false}))
            .unwrap();
        s.agent_charter_set(&owner, &agent.id, &off).unwrap();
        for charter in [json!("{\"ask_may_use\":true}"), Value::Null] {
            let unstamped = json!({"governance": [{"id": agent.id,
                "policy": "{\"modes\":{\"read\":\"auto\"}}",
                "updated_at": "2099-01-01T00:00:00Z", "charter": charter}]});
            s.agents_sync_apply(&unstamped).unwrap();
            assert_eq!(s.agent_charter(&agent.id).unwrap(), off, "{charter}");
            assert!(!s.ask_may_use(&agent.id));
        }
        assert_eq!(
            s.effective_policy(Some(&agent.id)).unwrap().mode("read"),
            "auto",
            "its policy is taken"
        );
    }

    /// A charter belongs to an agent, by the one agent-id rule the
    /// clearance uses (`agent_id_shaped`): an id of another shape — listed
    /// in the synced directory or not — takes no charter from the owner or
    /// a peer, and Ask may never use it.
    #[test]
    fn test_a_charter_takes_the_one_agent_id_rule() {
        let s = Store::open_in_memory().unwrap();
        let owner = Actor::new("human:dashboard");
        let odd = "ag-not.an-agent";
        s.agents_sync_apply(
            &json!({"directory": [{"agent_id": odd, "node_id": "nd_other",
            "node_name": "Other", "name": "Odd", "harness": "claude_code", "enabled": 1,
            "removed": 0, "updated_at": crate::time::now_utc()}]}),
        )
        .unwrap();
        assert!(
            s.agent_directory()
                .unwrap()
                .iter()
                .any(|(a, _, _)| a.id == odd),
            "known to the directory"
        );
        let on = Charter::default()
            .merged(&json!({"ask_may_use": true}))
            .unwrap();
        assert!(s.agent_charter_set(&owner, odd, &on).is_err());
        assert!(s
            .agent_clearance_set(&owner, odd, &super::super::clearance::Clearance::nothing())
            .is_err());
        // a peer's charter for it is left aside, as its clearance is
        s.agents_sync_apply(&peer_row(
            odd,
            &json!({}),
            "2026-01-01T00:00:00Z",
            &json!({"ask_may_use": true}),
            "2026-06-01T00:00:00Z",
        ))
        .unwrap();
        assert_eq!(s.agent_charter_stored(odd).unwrap(), None);
        // one already stored (an earlier build took it) still lets Ask
        // use nothing
        s.lock()
            .execute(
                "UPDATE governance SET charter = '{\"ask_may_use\":true}' WHERE id = ?1",
                [odd],
            )
            .unwrap();
        assert!(!s.ask_may_use(odd));
        // an agent's own id is held to the same rule and passes
        let agent = new_agent(&s, "Docs hand");
        s.agent_charter_set(&owner, &agent.id, &on).unwrap();
        assert!(s.ask_may_use(&agent.id));
    }

    /// Taking a moved agent's charter: only a newer one than the one held,
    /// with the stamp it came with (never "now").
    #[test]
    fn test_adopting_a_carried_charter_keeps_the_newer() {
        let s = Store::open_in_memory().unwrap();
        let owner = Actor::new("human:dashboard");
        let id = "ag_movetest";
        let (jan, june) = ("2026-01-01T00:00:00Z", "2026-06-01T00:00:00Z");
        let older = r#"{"role":"Older","ask_may_use":true}"#;
        let newer = r#"{"role":"Newer","ask_may_use":false}"#;
        assert!(s.agent_charter_adopt(&owner, id, newer, june).unwrap());
        assert!(!s.agent_charter_adopt(&owner, id, older, jan).unwrap());
        assert_eq!(s.agent_charter(id).unwrap().role, "Newer");
        assert_eq!(
            s.agent_charter_stored(id).unwrap(),
            Some((newer.to_string(), june.to_string()))
        );
        // one carried without a stamp only stands in for none
        assert!(!s.agent_charter_adopt(&owner, id, older, "").unwrap());
        let fresh = "ag_movetest2";
        assert!(s.agent_charter_adopt(&owner, fresh, older, "").unwrap());
        assert!(s.agent_charter_adopt(&owner, fresh, newer, jan).unwrap());
        assert_eq!(s.agent_charter(fresh).unwrap().role, "Newer");
        assert!(s
            .agent_charter_adopt(&owner, "global", newer, june)
            .is_err());
        assert!(s.agent_charter_adopt(&owner, "nope", newer, june).is_err());
    }
}
