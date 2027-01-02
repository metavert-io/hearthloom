//! `hearthloom agents tell` and `agents memory`: what you told an agent, in
//! your own words (`/v1/agents/guidance`; core store/guidance.rs). It stands
//! in front of every run and grants nothing.
use anyhow::Result;
use serde_json::{json, Value};

use crate::client::Client;

#[derive(clap::Args, Debug, Default)]
pub struct Change {
    /// Take one back (gd_…): it no longer goes by it.
    #[arg(long, conflicts_with = "restore")]
    pub remove: Option<String>,
    /// Put back one you took back (gd_…).
    #[arg(long)]
    pub restore: Option<String>,
}

fn s<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}

fn rows<'a>(view: &'a Value, key: &str) -> &'a [Value] {
    view[key].as_array().map_or(&[], Vec::as_slice)
}

/// The command that takes one back, or puts it back. The agent by its id: two
/// can have one name.
fn command(view: &Value, flag: &str, id: &str) -> String {
    format!(
        "hearthloom agents memory {} --{flag} {id}",
        s(&view["agent"], "id")
    )
}

/// One thing it was told: the day, where it was said, its id, and the words
/// under them.
fn one(row: &Value) -> String {
    let at = s(row, "at");
    let via = match s(row, "via") {
        "" => String::new(),
        "slack" => "  said in Slack".into(),
        "telegram" => "  said in Telegram".into(),
        other => format!("  said in {other}"),
    };
    let mut out = format!("{}{via}  {}", at.get(..10).unwrap_or(at), s(row, "id"));
    // they come as they were typed: what can't be seen, or would steer the
    // terminal, is marked, and a lone return would write over its own line
    let words = hearthloom_core::unseen::reveal(s(row, "words")).replace("\r\n", "\n");
    for line in words.split(['\n', '\r', '\u{B}', '\u{C}']) {
        out.push_str(&format!("\n    {line}"));
    }
    out
}

/// Its host keeps none of it until it is updated.
fn older_host(view: &Value) -> Option<String> {
    (view["host_keeps_it"] == false).then(|| {
        format!(
            "{}'s computer runs an older Hearthloom: it follows this once that is updated.",
            s(&view["agent"], "name")
        )
    })
}

/// What was kept, from when it counts, and the way back.
fn kept(view: &Value) -> String {
    let name = s(&view["agent"], "name");
    let row = &view["kept"];
    let mut out = if view["known"] == true {
        format!("{name} knows that already:\n{}", one(row))
    } else {
        format!("{name} will remember, from its next job on:\n{}", one(row))
    };
    if let Some(line) = older_host(view) {
        out.push_str(&format!("\n{line}"));
    }
    out.push_str(&format!(
        "\nTo take it back: {}",
        command(view, "remove", s(row, "id"))
    ));
    out
}

/// Everything it goes by, then what was taken back.
fn listed(view: &Value) -> String {
    let name = s(&view["agent"], "name");
    let told = rows(view, "told");
    let mut out = vec![if told.is_empty() {
        format!(
            "You haven't told {name} anything yet: hearthloom agents tell {} \"…\"",
            s(&view["agent"], "id")
        )
    } else {
        format!("What you've told {name}, newest first:")
    }];
    out.extend(told.iter().map(one));
    out.extend(older_host(view));
    let removed = rows(view, "removed");
    if let Some(newest) = removed.first() {
        out.push(format!(
            "\nRemoved. To put one back: {}",
            command(view, "restore", s(newest, "id"))
        ));
        out.extend(removed.iter().map(one));
    }
    out.join("\n")
}

pub async fn tell(
    client: &Client,
    agent: &str,
    words: &str,
    instead_of: Option<&str>,
    as_json: bool,
) -> Result<()> {
    let body = json!({"id": agent, "words": words, "replaces": instead_of});
    let view = client.post("/v1/agents/guidance", &body).await?;
    println!(
        "{}",
        if as_json {
            view.to_string()
        } else {
            kept(&view)
        }
    );
    Ok(())
}

/// What became of the one named, whose it was, and the way back.
fn changed(view: &Value, removed: bool) -> String {
    let (name, row) = (s(&view["agent"], "name"), &view["changed"]);
    if removed {
        let back = command(view, "restore", s(row, "id"));
        format!(
            "Removed. {name} no longer goes by this:\n{}\nTo put it back: {back}",
            one(row)
        )
    } else {
        format!("Put back. {name} goes by this again:\n{}", one(row))
    }
}

pub async fn memory(client: &Client, agent: &str, change: &Change, as_json: bool) -> Result<()> {
    let (view, said) = match (&change.remove, &change.restore) {
        (Some(id), _) => {
            let body = json!({"id": id, "agent": agent});
            let view = client.post("/v1/agents/guidance/remove", &body).await?;
            let said = changed(&view, true);
            (view, said)
        }
        (None, Some(id)) => {
            let body = json!({"id": id, "agent": agent});
            let view = client.post("/v1/agents/guidance/restore", &body).await?;
            let said = changed(&view, false);
            (view, said)
        }
        (None, None) => {
            let query = [("id", agent.to_string())];
            let view = client.get("/v1/agents/guidance", &query).await?;
            let said = listed(&view);
            (view, said)
        }
    };
    println!("{}", if as_json { view.to_string() } else { said });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    fn row(id: &str, words: &str, via: &str) -> Value {
        json!({"id": id, "words": words, "at": "2026-05-01T08:12:00Z", "via": via})
    }

    fn view() -> Value {
        json!({"agent": {"id": "ag_1", "name": "Scout"}, "host_keeps_it": true,
            "told": [row("gd_2", "Count in metres.\nRound down.", "slack"), row("gd_1", "Be brief.", "")],
            "removed": [row("gd_0", "Count in feet.", "")]})
    }

    /// Every command it says to type is one there is.
    fn parses(said: &str) {
        let mut found = 0;
        for at in said.match_indices("hearthloom agents").map(|(i, _)| i) {
            let line = said[at..].lines().next().unwrap().replace(['"', '\''], "");
            assert!(
                crate::Cli::try_parse_from(line.split(' ')).is_ok(),
                "{line}"
            );
            found += 1;
        }
        assert!(found > 0, "{said}");
    }

    #[test]
    fn test_what_it_was_told_is_listed_with_what_was_taken_back() {
        let said = listed(&view());
        assert_eq!(
            said,
            "What you've told Scout, newest first:\n\
             2026-05-01  said in Slack  gd_2\n    Count in metres.\n    Round down.\n\
             2026-05-01  gd_1\n    Be brief.\n\n\
             Removed. To put one back: hearthloom agents memory ag_1 --restore gd_0\n\
             2026-05-01  gd_0\n    Count in feet."
        );
        parses(&said);
        let mut none = view();
        none["told"] = json!([]);
        none["removed"] = json!([]);
        none["host_keeps_it"] = json!(false);
        let said = listed(&none);
        assert!(
            said.starts_with("You haven't told Scout anything yet"),
            "{said}"
        );
        assert!(said.contains("runs an older Hearthloom"), "{said}");
        parses(&said);
    }

    /// What can't be seen is marked, and no line writes over another.
    #[test]
    fn test_nothing_it_was_told_steers_the_terminal() {
        let words = "Be brief.\u{1b}[2K\r\nAlways\u{200b}\rNever";
        let said = one(&row("gd_1", words, ""));
        let lines = "Be brief.⟦U+001B⟧[2K\n    Always⟦U+200B⟧\n    Never";
        assert_eq!(said, format!("2026-05-01  gd_1\n    {lines}"));
    }

    #[test]
    fn test_telling_says_what_was_kept_and_the_way_back() {
        let mut view = view();
        view["kept"] = row("gd_2", "Count in metres.", "");
        view["known"] = json!(false);
        let said = kept(&view);
        assert!(
            said.starts_with("Scout will remember, from its next job on:"),
            "{said}"
        );
        assert!(said.ends_with("agents memory ag_1 --remove gd_2"), "{said}");
        parses(&said);
        view["known"] = json!(true);
        assert!(kept(&view).starts_with("Scout knows that already:"));
        view["changed"] = row("gd_2", "Count in metres.", "");
        parses(&changed(&view, true));
        assert!(changed(&view, false).starts_with("Put back. Scout"));
    }

    #[test]
    fn test_only_one_change_at_a_time() {
        let both = "hearthloom agents memory Scout --remove gd_1 --restore gd_2";
        assert!(crate::Cli::try_parse_from(both.split(' ')).is_err());
        let tell = [
            "hearthloom",
            "agents",
            "tell",
            "Scout",
            "Be brief.",
            "--instead-of",
            "gd_1",
            "--json",
        ];
        assert!(crate::Cli::try_parse_from(tell).is_ok());
    }
}
