//! Agent recipes (0.5.102): a template the owner fills in to make a task or
//! a standing order for an agent. A recipe is a note of kind
//! `agent-recipe` (store `AGENT_RECIPE_KIND`, owner-only like an Ask
//! recipe) whose body opens with a `---recipe` block, then the objective's
//! text with `{{key}}` where each field's value goes:
//!
//! ```text
//! ---recipe
//! summary: Checks a repository's dependencies and lists what to update.
//! needs: read, files
//! agent: Desk hand
//! field: repo | Repository folder | text
//! field: since | Advisories since | date | optional
//! check: file dependency-report.md
//! check: owner Did the report list every advisory with a fix version?
//! report: what needs updating, most urgent first
//! schedule: weekly mon 09:00
//! ---
//! Check the repository at {{repo}} for advisories published since {{since}}.
//! ```
//!
//! Everything in the block is a REQUEST: `needs` are the action classes the
//! work asks for (each still decided by the agent's policy), `agent` a
//! preference (the owner's pick wins), `schedule` a suggestion for a
//! standing order. A recipe grants nothing and changes no rule. `check`
//! lines become the task's acceptance checks, frozen when it is made.
//! `skill` and `tool` lines name what a later version hands the run; they
//! are kept and shown, never acted on yet.
//!
//! Parsing and filling are pure (no store, no clock), so the CLI checks a
//! recipe the same way the node does.

use std::collections::BTreeMap;

use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// The longest a filled-in objective is: what a standing order keeps of one
/// too.
const OBJECTIVE_CHARS: usize = 8000;

/// The most a filled-in value may hold.
pub const FIELD_VALUE_CHARS: usize = 2000;
/// Fields, checks and lists a recipe may name.
pub const MAX_FIELDS: usize = 20;
pub const MAX_CHECKS: usize = 10;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FieldKind {
    Text,
    Longtext,
    Number,
    Date,
    Choice,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Field {
    pub key: String,
    pub label: String,
    pub kind: FieldKind,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default)]
    pub optional: bool,
}

/// An acceptance check: frozen into the task when it is made, never
/// changed by its run (daemon `agents/checks.rs`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Check {
    /// A file the run must leave, non-empty, at this path inside its
    /// working folder, written since the task was made unless `any_age`
    /// (`check: file <path> any-age`: a file already there counts too, for
    /// work whose right outcome can be "nothing to change"). An older node
    /// ignores `any_age` and keeps the stricter rule.
    File {
        path: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        any_age: bool,
    },
    /// A yes/no question the owner answers once the run is done.
    Owner { question: String },
    /// A script of the agent's repository, at the commit the owner names
    /// (writing it is the approval), run by the host in a sandbox that reads
    /// the working folder and writes none of it, with no network and no
    /// secrets: exit 0 passes (0.5.102, daemon `agents/checks.rs`).
    Script { path: String, commit: String },
}

impl Check {
    /// Read one `check:` line's value (`file <path> [any-age]` |
    /// `owner <question>` | `script <path> @ <commit>`).
    pub fn parse(spec: &str) -> Result<Check> {
        let spec = spec.trim();
        let (kind, rest) = spec.split_once(char::is_whitespace).unwrap_or((spec, ""));
        let rest = rest.trim();
        match kind {
            "file" => {
                // a last word `any-age` lets a file already there count
                let (path, any_age) = match rest.rsplit_once(char::is_whitespace) {
                    Some((path, "any-age")) => (path.trim_end(), true),
                    _ => (rest, false),
                };
                check_relative_path(path)?;
                Ok(Check::File {
                    path: path.into(),
                    any_age,
                })
            }
            "owner" => {
                if rest.is_empty() || rest.chars().count() > 300 {
                    bail!("an owner check asks one question of up to 300 characters");
                }
                Ok(Check::Owner {
                    question: rest.into(),
                })
            }
            "script" => {
                // a commit id never holds `@`; a path may
                let (path, commit) = rest
                    .rsplit_once('@')
                    .map(|(p, c)| (p.trim(), c.trim()))
                    .ok_or_else(|| {
                        anyhow::anyhow!("a script check names its commit: `script <path> @ <commit>`")
                    })?;
                check_relative_path(path)?;
                if !matches!(commit.len(), 40 | 64)
                    || !commit
                        .bytes()
                        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                {
                    bail!("a script check's commit is its full id (40 or 64 lowercase hex), not {commit:?}");
                }
                Ok(Check::Script {
                    path: path.into(),
                    commit: commit.into(),
                })
            }
            other => bail!(
                "a check is `file <path> [any-age]`, `owner <question>` or `script <path> @ <commit>`, not {other:?}"
            ),
        }
    }
}

/// A path inside a run's working folder: relative, no `..`, no `~`, no
/// backslash, at most 200 characters.
pub fn check_relative_path(path: &str) -> Result<()> {
    let ok = !path.is_empty()
        && path.chars().count() <= 200
        && !path.starts_with('/')
        && !path.starts_with('~')
        && !path.contains('\\')
        && !path.contains('\0')
        && path.split('/').all(|part| !part.is_empty() && part != "..");
    if ok {
        Ok(())
    } else {
        bail!("a file check names a path inside the working folder (relative, no `..`): {path:?}")
    }
}

/// A recipe's suggested schedule, in the standing orders' own shape
/// (`kind` daily | weekly | hours); the time zone is the caller's.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Suggested {
    Daily { at: String },
    Weekly { day: String, at: String },
    Hours { every: u32 },
}

impl Suggested {
    /// `daily 09:00` | `weekly mon 09:00` | `every 6 hours`.
    pub fn parse(spec: &str) -> Result<Suggested> {
        let words: Vec<&str> = spec.split_whitespace().collect();
        let at = |s: &str| -> Result<String> {
            let (h, m) = s
                .split_once(':')
                .ok_or_else(|| anyhow!("a time is HH:MM"))?;
            match (h.parse::<u32>(), m.parse::<u32>()) {
                (Ok(h), Ok(m)) if h < 24 && m < 60 && m.to_string().len() <= 2 => {
                    Ok(format!("{h:02}:{m:02}"))
                }
                _ => bail!("a time is HH:MM"),
            }
        };
        const DAYS: &[&str] = &["mon", "tue", "wed", "thu", "fri", "sat", "sun"];
        match words.as_slice() {
            ["daily", t] => Ok(Suggested::Daily { at: at(t)? }),
            ["weekly", d, t] if DAYS.contains(&d.to_ascii_lowercase().as_str()) => {
                Ok(Suggested::Weekly {
                    day: d.to_ascii_lowercase(),
                    at: at(t)?,
                })
            }
            ["every", n, "hours" | "hour"] => match n.parse::<u32>() {
                Ok(n) if (1..=168).contains(&n) => Ok(Suggested::Hours { every: n }),
                _ => bail!("every N hours, N from 1 to 168"),
            },
            _ => bail!("a schedule is `daily 09:00`, `weekly mon 09:00` or `every 6 hours`"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Recipe {
    pub summary: String,
    pub needs: Vec<String>,
    pub agent: Option<String>,
    pub report: Option<String>,
    pub schedule: Option<Suggested>,
    pub fields: Vec<Field>,
    pub checks: Vec<Check>,
    /// Named for a later version (skills and tools for the run); kept and
    /// shown, never acted on yet.
    pub skills: Vec<String>,
    pub tools: Vec<String>,
    /// The objective's text, `{{key}}` where a field's value goes.
    pub template: String,
}

/// The content hash a task records of the recipe it came from: the whole
/// body, so any change to what it says shows as another version.
pub fn digest(body: &str) -> String {
    format!("{:x}", Sha256::digest(body.as_bytes()))
}

fn valid_key(key: &str) -> bool {
    (1..=40).contains(&key.len())
        && key
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// The `{{key}}` names a text uses, in order of first use.
fn placeholders(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        match after.find("}}") {
            Some(end) => {
                let key = after[..end].trim().to_string();
                if !out.contains(&key) {
                    out.push(key);
                }
                rest = &after[end + 2..];
            }
            None => break,
        }
    }
    out
}

impl Recipe {
    /// Read a recipe note's body. Refuses anything it can't read whole: an
    /// unknown line, a need that isn't an action class, a placeholder no
    /// field defines, a field the text never uses.
    pub fn parse(body: &str, action_classes: &[&str]) -> Result<Recipe> {
        let rest = body
            .trim_start()
            .strip_prefix("---recipe")
            .ok_or_else(|| anyhow!("a recipe opens with a ---recipe block"))?;
        let end = rest
            .find("\n---")
            .ok_or_else(|| anyhow!("the ---recipe block needs a closing --- line"))?;
        let (block, after) = (&rest[..end], &rest[end + 4..]);
        let mut recipe = Recipe {
            template: after
                .trim_start_matches(['\r', '\n'])
                .trim_end()
                .to_string(),
            ..Recipe::default()
        };
        let list = |v: &str| -> Vec<String> {
            v.split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        };
        for line in block.lines().map(str::trim).filter(|l| !l.is_empty()) {
            let (key, value) = line
                .split_once(':')
                .map(|(k, v)| (k.trim(), v.trim()))
                .ok_or_else(|| anyhow!("a recipe line is `name: value`: {line:?}"))?;
            match key {
                "summary" => recipe.summary = value.into(),
                "needs" => {
                    for need in list(value) {
                        if !action_classes.contains(&need.as_str()) {
                            bail!(
                                "{need:?} isn't a kind of action (one of: {})",
                                action_classes.join(", ")
                            );
                        }
                        if !recipe.needs.contains(&need) {
                            recipe.needs.push(need);
                        }
                    }
                }
                "agent" => recipe.agent = Some(value.into()).filter(|v: &String| !v.is_empty()),
                "report" => recipe.report = Some(value.into()).filter(|v: &String| !v.is_empty()),
                "schedule" => recipe.schedule = Some(Suggested::parse(value)?),
                "field" => recipe.fields.push(parse_field(value)?),
                "check" => recipe.checks.push(Check::parse(value)?),
                "skill" => recipe.skills.extend(list(value)),
                "tool" => recipe.tools.extend(list(value)),
                other => bail!("{other:?} isn't a recipe line (summary, needs, agent, field, check, report, schedule, skill, tool)"),
            }
        }
        if recipe.template.is_empty() {
            bail!("a recipe needs the objective's text after its block");
        }
        if recipe.fields.len() > MAX_FIELDS || recipe.checks.len() > MAX_CHECKS {
            bail!("a recipe holds at most {MAX_FIELDS} fields and {MAX_CHECKS} checks");
        }
        let mut keys = Vec::new();
        for f in &recipe.fields {
            if keys.contains(&f.key) {
                bail!("the field {:?} is named twice", f.key);
            }
            keys.push(f.key.clone());
        }
        let used = placeholders(&recipe.template);
        if let Some(missing) = used.iter().find(|k| !keys.contains(k)) {
            bail!("the text uses {{{{{missing}}}}}, which no field defines");
        }
        if let Some(unused) = keys.iter().find(|k| !used.contains(k)) {
            bail!("the field {unused:?} is never used in the text");
        }
        Ok(recipe)
    }

    /// The objective with every field filled in. Each value is checked by
    /// its field's kind; a text value is one line, and no value may hold
    /// `{{` (it would read as another field).
    pub fn fill(&self, values: &BTreeMap<String, String>) -> Result<String> {
        if let Some(extra) = values
            .keys()
            .find(|k| !self.fields.iter().any(|f| &f.key == *k))
        {
            bail!("the recipe has no field {extra:?}");
        }
        let mut filled = BTreeMap::new();
        for f in &self.fields {
            let value = values.get(&f.key).map(|v| v.trim()).unwrap_or("");
            check_value(f, value)?;
            filled.insert(f.key.as_str(), value);
        }
        // every `{{ … }}` span by its trimmed key, as `placeholders` reads
        // them — `{{key }}` or `{{\tkey}}` too, never left in the text
        let mut text = String::with_capacity(self.template.len());
        let mut rest = self.template.as_str();
        while let Some(start) = rest.find("{{") {
            let after = &rest[start + 2..];
            let Some(end) = after.find("}}") else { break };
            text.push_str(&rest[..start]);
            match filled.get(after[..end].trim()) {
                Some(value) => text.push_str(value),
                None => text.push_str(&rest[start..start + 2 + end + 2]),
            }
            rest = &after[end + 2..];
        }
        text.push_str(rest);
        if text.chars().count() > OBJECTIVE_CHARS {
            bail!(
                "filled in, the objective is longer than a task's {} characters",
                OBJECTIVE_CHARS
            );
        }
        Ok(text)
    }
}

fn parse_field(spec: &str) -> Result<Field> {
    let parts: Vec<&str> = spec.split('|').map(str::trim).collect();
    let key = parts.first().copied().unwrap_or("");
    if !valid_key(key) {
        bail!("a field's name is 1–40 of a-z, 0-9 and _: {key:?}");
    }
    let label = parts
        .get(1)
        .copied()
        .filter(|l| !l.is_empty())
        .unwrap_or(key);
    let kind = match parts.get(2).copied().unwrap_or("text") {
        "text" => FieldKind::Text,
        "longtext" => FieldKind::Longtext,
        "number" => FieldKind::Number,
        "date" => FieldKind::Date,
        "choice" => FieldKind::Choice,
        other => bail!("a field is text, longtext, number, date or choice, not {other:?}"),
    };
    let mut optional = false;
    let mut options = Vec::new();
    for extra in parts.iter().skip(3) {
        if *extra == "optional" {
            optional = true;
        } else if kind == FieldKind::Choice && options.is_empty() {
            options = extra
                .split(',')
                .map(|o| o.trim().to_string())
                .filter(|o| !o.is_empty())
                .collect();
        } else if !extra.is_empty() {
            bail!("the field {key:?} has an extra part {extra:?}");
        }
    }
    if kind == FieldKind::Choice && options.is_empty() {
        bail!("the choice field {key:?} lists its options");
    }
    Ok(Field {
        key: key.into(),
        label: label.into(),
        kind,
        options,
        optional,
    })
}

fn check_value(f: &Field, value: &str) -> Result<()> {
    if value.is_empty() {
        return if f.optional {
            Ok(())
        } else {
            Err(anyhow!("{} is needed", f.label))
        };
    }
    if value.chars().count() > FIELD_VALUE_CHARS {
        bail!("{} holds at most {FIELD_VALUE_CHARS} characters", f.label);
    }
    if value.contains("{{") || value.contains("}}") {
        bail!("{} can't hold {{{{ or }}}}", f.label);
    }
    if f.kind != FieldKind::Longtext && value.contains(['\n', '\r']) {
        bail!("{} is one line", f.label);
    }
    match f.kind {
        FieldKind::Number if value.parse::<f64>().map_or(true, |n| !n.is_finite()) => {
            bail!("{} is a number", f.label)
        }
        FieldKind::Date if chrono::NaiveDate::parse_from_str(value, "%Y-%m-%d").is_err() => {
            bail!("{} is a date, YYYY-MM-DD", f.label)
        }
        FieldKind::Choice if !f.options.iter().any(|o| o == value) => {
            bail!("{} is one of: {}", f.label, f.options.join(", "))
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLASSES: &[&str] = &["read", "files", "web", "communicate", "other"];

    fn body() -> &'static str {
        "---recipe\n\
         summary: Checks a repository's dependencies.\n\
         needs: read, files\n\
         agent: Desk hand\n\
         field: repo | Repository folder | text\n\
         field: since | Since | date | optional\n\
         field: depth | Depth | choice | brief, full\n\
         check: file reports/deps.md\n\
         check: owner Did it list every advisory?\n\
         report: what to update\n\
         schedule: weekly Mon 9:30\n\
         ---\n\
         Check {{repo}} for advisories since {{since}}, {{ depth }} report."
    }

    #[test]
    fn test_a_recipe_reads_whole_and_fills_in_its_fields() {
        let r = Recipe::parse(body(), CLASSES).unwrap();
        assert_eq!(r.needs, vec!["read", "files"]);
        assert_eq!(r.agent.as_deref(), Some("Desk hand"));
        assert_eq!(
            r.schedule,
            Some(Suggested::Weekly {
                day: "mon".into(),
                at: "09:30".into()
            })
        );
        assert_eq!(r.checks.len(), 2);
        let values = |pairs: &[(&str, &str)]| {
            pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect::<BTreeMap<_, _>>()
        };
        assert_eq!(
            r.fill(&values(&[("repo", "~/src/app"), ("depth", "brief")]))
                .unwrap(),
            "Check ~/src/app for advisories since , brief report."
        );
        // each value as its field says
        for bad in [
            values(&[("depth", "brief")]),
            values(&[("repo", "a\nb"), ("depth", "brief")]),
            values(&[("repo", "x {{depth}}"), ("depth", "brief")]),
            values(&[("repo", "x"), ("depth", "huge")]),
            values(&[("repo", "x"), ("depth", "brief"), ("since", "tomorrow")]),
            values(&[("repo", "x"), ("depth", "brief"), ("extra", "y")]),
        ] {
            assert!(r.fill(&bad).is_err(), "{bad:?}");
        }
        // any spelling parse reads as the key is filled in
        let spaced = Recipe::parse(
            &body()
                .replace("{{ depth }}", "{{depth  }}")
                .replace("{{repo}}", "{{\trepo}}"),
            CLASSES,
        )
        .unwrap();
        assert_eq!(
            spaced
                .fill(&values(&[("repo", "~/src/app"), ("depth", "brief")]))
                .unwrap(),
            "Check ~/src/app for advisories since , brief report."
        );
    }

    #[test]
    fn test_a_script_check_names_its_commit() {
        let commit = "a".repeat(40);
        assert_eq!(
            Check::parse(&format!("script checks/verify.sh @ {commit}")).unwrap(),
            Check::Script {
                path: "checks/verify.sh".into(),
                commit: commit.clone()
            }
        );
        // a path may hold `@`; the commit is after the last one
        assert_eq!(
            Check::parse(&format!("script checks/@2/verify @ {commit}")).unwrap(),
            Check::Script {
                path: "checks/@2/verify".into(),
                commit: commit.clone()
            }
        );
        for bad in [
            "script checks/verify.sh".to_string(),
            "script checks/verify.sh @ abc123".to_string(),
            format!("script /etc/x @ {commit}"),
            format!("script ../x @ {commit}"),
            format!("script x @ {}", "A".repeat(40)),
        ] {
            assert!(Check::parse(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn test_a_file_check_may_let_a_file_already_there_count() {
        assert_eq!(
            Check::parse("file report.md").unwrap(),
            Check::File {
                path: "report.md".into(),
                any_age: false
            }
        );
        assert_eq!(
            Check::parse("file  reports/deps.md   any-age ").unwrap(),
            Check::File {
                path: "reports/deps.md".into(),
                any_age: true
            }
        );
        // only a last word of its own; a file named any-age is a path
        assert_eq!(
            Check::parse("file any-age").unwrap(),
            Check::File {
                path: "any-age".into(),
                any_age: false
            }
        );
        assert!(Check::parse("file ../x.md any-age").is_err());
        assert!(Check::parse("file any-age any-age").is_ok());
        // the wire keeps today's shape unless asked, and reads it back
        let strict = serde_json::to_value(Check::parse("file a.md").unwrap()).unwrap();
        assert_eq!(strict, serde_json::json!({"kind": "file", "path": "a.md"}));
        let loose = serde_json::to_value(Check::parse("file a.md any-age").unwrap()).unwrap();
        assert_eq!(
            loose,
            serde_json::json!({"kind": "file", "path": "a.md", "any_age": true})
        );
        let back: Check = serde_json::from_value(strict).unwrap();
        assert_eq!(
            back,
            Check::File {
                path: "a.md".into(),
                any_age: false
            }
        );
    }

    #[test]
    fn test_a_recipe_that_cant_be_read_whole_is_refused() {
        for bad in [
            "no block at all",
            "---recipe\nneeds: read\nno closing line",
            "---recipe\nneeds: launch\n---\ntext",
            "---recipe\ncolour: blue\n---\ntext",
            "---recipe\n---\nuses {{missing}}",
            "---recipe\nfield: unused | Unused\n---\ntext",
            "---recipe\nfield: a | A\nfield: a | A again\n---\n{{a}}",
            "---recipe\ncheck: file ../outside.md\n---\ntext",
            "---recipe\ncheck: file /etc/passwd\n---\ntext",
            "---recipe\ncheck: run rm -rf\n---\ntext",
            "---recipe\nschedule: hourly\n---\ntext",
            "---recipe\nfield: c | C | choice\n---\n{{c}}",
            "---recipe\nneeds: read\n---\n",
        ] {
            assert!(Recipe::parse(bad, CLASSES).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn test_a_recipes_digest_changes_with_any_change() {
        assert_ne!(digest(body()), digest(&body().replace("Mon", "Tue")));
        assert_eq!(digest(body()), digest(body()));
    }
}
