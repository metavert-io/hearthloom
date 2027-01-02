//! `hearthloom channels`: send what your agents tell you to a messaging
//! channel of your own (`/v1/channels*`; daemon channels/). Every step the
//! Integrations page has. Tokens are read from stdin, never from an argument:
//! shell history and `ps` would keep them.
use std::time::Duration;

use anyhow::{bail, Result};
use serde_json::{json, Map, Value};

use crate::client::Client;

#[derive(clap::Subcommand, Debug)]
pub enum Cmd {
    /// What is connected, and how it is going (the default).
    List,
    /// How to make the app and where its tokens are.
    Setup { channel: String },
    /// Connect on this node: it asks for the tokens, or reads them from
    /// stdin, one a line. Again with new ones replaces them: those of the
    /// same app keep the pairing and settings, others begin afresh.
    Connect {
        channel: String,
        /// Another node of yours has it and is gone: send from here instead.
        #[arg(long)]
        take_over: bool,
    },
    /// Show a code to send to the bot, and wait until it arrives.
    Pair {
        channel: String,
        /// Show the code and leave; `list` says when it arrived.
        #[arg(long)]
        no_wait: bool,
    },
    /// The private places it can send to besides your direct messages.
    Places { channel: String },
    /// Change what it may show, who sends, where and when.
    Set {
        channel: String,
        #[command(flatten)]
        change: Change,
    },
    /// Whether what you ask the bot is answered there (off until you turn it
    /// on), and what an answer may look up besides memories. Only you are
    /// answered, and it shows no more than the channel may, never anything
    /// from the vault. In an agent's own place (`set --agent-place`) that
    /// agent answers: it keeps what you tell it, and a job you ask for waits
    /// for your OK in Hearthloom. Nothing else is changed from there.
    Answer {
        channel: String,
        /// `on` or `off`; neither says how it stands.
        #[arg(value_parser = ["on", "off"])]
        to: Option<String>,
        #[command(flatten)]
        sees: crate::sees::Switches,
    },
    /// Send yourself a test message.
    Test {
        channel: String,
        /// To this agent's place (its id).
        #[arg(long)]
        agent: Option<String>,
    },
    /// Send nothing until `resume`. What comes meanwhile stays in Hearthloom.
    Pause { channel: String },
    /// Send again, from now on.
    Resume { channel: String },
    /// Forget who it sends to. The app stays connected.
    Unpair { channel: String },
    /// Stop, and delete the tokens from this node.
    Disconnect {
        channel: String,
        #[arg(long)]
        yes: bool,
    },
}

#[derive(clap::Args, Debug, Default)]
pub struct Change {
    /// What it may show: all (everything but the vault), compartments or none.
    #[arg(long)]
    pub memory: Option<String>,
    /// For `--memory compartments`: area:work,source:git,project:…
    #[arg(long)]
    pub compartments: Option<String>,
    /// Which agents send: `all`, or ids separated by commas.
    #[arg(long)]
    pub agents: Option<String>,
    /// Where: a place's id (see `places`), or `dm`.
    #[arg(long)]
    pub place: Option<String>,
    /// One agent's own place: <agent id>=<place's id>, or <agent id>= for
    /// none. Its messages go there, and while answers are on it is the one
    /// who answers what you write there. Can be given again.
    #[arg(long = "agent-place")]
    pub agent_place: Vec<String>,
    /// Hours in which nothing is sent: 22:00-07:00, or `off`.
    #[arg(long)]
    pub quiet: Option<String>,
    /// Their time zone, like Europe/Paris.
    #[arg(long)]
    pub tz: Option<String>,
}

impl Change {
    fn body(&self) -> Result<Value> {
        let mut out = Map::new();
        match (&self.memory, &self.compartments) {
            (None, None) => {}
            (memory, compartments) => {
                let memory = memory.as_deref().unwrap_or("compartments");
                let named = compartments.as_deref().map(crate::clearance::list);
                out.insert(
                    "clearance".into(),
                    json!({"memory": memory, "compartments": named.unwrap_or_default()}),
                );
            }
        }
        if let Some(agents) = &self.agents {
            let who = match agents.as_str() {
                "all" => json!("all"),
                "none" => json!([]),
                ids => json!(crate::clearance::list(ids)),
            };
            out.insert("senders".into(), who);
        }
        if let Some(place) = &self.place {
            out.insert("place".into(), json!(place));
        }
        let mut places = Map::new();
        for one in &self.agent_place {
            let Some((agent, place)) = one.split_once('=') else {
                bail!("--agent-place is <agent id>=<place's id>");
            };
            let place = (!place.is_empty()).then_some(place);
            places.insert(agent.trim().into(), json!(place));
        }
        if !places.is_empty() {
            out.insert("places".into(), Value::Object(places));
        }
        match self.quiet.as_deref() {
            Some("off") => {
                out.insert("quiet".into(), Value::Null);
            }
            Some(hours) => {
                let Some((from, to)) = hours.split_once('-') else {
                    bail!("--quiet is like 22:00-07:00, or off");
                };
                let Some(tz) = &self.tz else {
                    bail!("say their time zone too: --tz Europe/Paris");
                };
                out.insert("quiet".into(), json!({"from": from, "to": to, "tz": tz}));
            }
            None if self.tz.is_some() => bail!("--tz goes with --quiet"),
            None => {}
        }
        if out.is_empty() {
            bail!("say what to change (hearthloom channels set --help)");
        }
        Ok(Value::Object(out))
    }
}

fn s<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}

fn one<'a>(view: &'a Value, id: &str) -> Result<&'a Value> {
    let all = view["channels"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    all.iter().find(|c| c["id"] == id).ok_or_else(|| {
        let known: Vec<&str> = all.iter().map(|c| s(c, "id")).collect();
        anyhow::anyhow!("there is no channel {id:?}: {}", known.join(", "))
    })
}

/// Who answers in an agent's own place, or why it isn't that agent. Nothing
/// for your direct messages, nor from a node too old to say.
fn answers_there(c: &Value, place: &Value) -> String {
    if place["dm"] == true || place.get("why").is_none() {
        return String::new();
    }
    let a = &c["answers"];
    let says = match s(place, "why") {
        _ if c["status"] == "paused" => "doesn't answer while paused",
        _ if a["on"] != true => "doesn't answer: answers are off",
        "" if !s(a, "cant").is_empty() => "can't answer: see below",
        "" => "answers you there",
        why => why,
    };
    format!(" · {says}")
}

/// One channel as the terminal shows it.
fn lines(entry: &Value, agents: &Value) -> String {
    let name = s(entry, "name");
    let c = &entry["channel"];
    if c.is_null() {
        return format!(
            "{name}: not connected (hearthloom channels setup {})",
            s(entry, "id")
        );
    }
    let host = s(&c["host"], "name");
    let status = match s(c, "status") {
        "no_tokens" => "needs its tokens again",
        "connected" => "connected, not paired yet",
        "paused" => "paused",
        _ => "on",
    };
    let mut out = format!("{name}: {status} · {} · sent by {host}", s(c, "workspace"));
    let problem = &c["problem"];
    if !s(problem, "why").is_empty() {
        let only = s(problem, "only");
        let to = if only.is_empty() { "" } else { " to " };
        out.push_str(&format!("\n  not sending{to}{only}: {}", s(problem, "why")));
        if problem["tokens"] == true && c["mine"] == true {
            let id = s(entry, "id");
            out.push_str(&format!("\n  new tokens: hearthloom channels connect {id}"));
        }
    }
    if ["connected", "no_tokens"].contains(&s(c, "status")) {
        return out;
    }
    let called = |id: &str| {
        let all = agents.as_array().into_iter().flatten();
        all.clone()
            .find(|a| a["id"] == id)
            .map_or(id.to_string(), |a| s(a, "name").to_string())
    };
    let who = match &c["senders"] {
        Value::Object(o) => {
            let ids = o["only"].as_array().cloned().unwrap_or_default();
            let names: Vec<String> = ids.iter().filter_map(|i| i.as_str()).map(called).collect();
            if names.is_empty() {
                "none".into()
            } else {
                names.join(", ")
            }
        }
        _ => "all".into(),
    };
    out.push_str(&format!("\n  shows    {}", s(c, "reads")));
    out.push_str(&format!("\n  agents   {who}"));
    out.push_str(&format!("\n  place    {}", s(&c["place"], "name")));
    for (agent, place) in c["places"].as_object().into_iter().flatten() {
        out.push_str(&format!(
            "\n           {} → {}{}",
            called(agent),
            s(place, "name"),
            answers_there(c, place)
        ));
    }
    let q = &c["quiet"];
    if q.is_object() {
        out.push_str(&format!(
            "\n  quiet    {}-{} ({})",
            s(q, "from"),
            s(q, "to"),
            s(q, "tz")
        ));
    }
    let a = &c["answers"];
    if a["on"] == true {
        let kinds = a["kinds"].as_array().into_iter().flatten();
        let seen: Vec<&str> = kinds
            .filter(|k| k["by_clearance"] != true && s(k, "level") != "off")
            .map(|k| s(k, "name"))
            .collect();
        let besides = if seen.is_empty() {
            "nothing".into()
        } else {
            seen.join(", ")
        };
        out.push_str(&format!("\n  answers  on · besides memories: {besides}"));
        if !s(a, "cant").is_empty() {
            out.push_str(&format!("\n           {}", s(a, "cant")));
        }
    } else {
        out.push_str("\n  answers  off");
    }
    out.push_str(&format!(
        "\n  waiting  {} · not sent today {} · last sent {}",
        c["waiting"],
        c["failed_today"],
        c["last_sent"].as_str().unwrap_or("never")
    ));
    out
}

fn print(view: &Value, id: Option<&str>, as_json: bool) -> Result<()> {
    if as_json {
        println!("{view}");
        return Ok(());
    }
    for entry in view["channels"].as_array().into_iter().flatten() {
        if id.is_none_or(|id| entry["id"] == id) {
            println!("{}", lines(entry, &view["agents"]));
        }
    }
    Ok(())
}

/// Each token to the field whose beginning it has; none is ever quoted back.
fn sorted(fields: &[Value], given: &str) -> Result<Value> {
    let mut out = Map::new();
    for line in given.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let Some(field) = fields.iter().find(|f| line.starts_with(s(f, "starts"))) else {
            let begin: Vec<&str> = fields.iter().map(|f| s(f, "starts")).collect();
            bail!(
                "one of the lines is no token: they begin with {}",
                begin.join(" and ")
            );
        };
        out.insert(s(field, "id").into(), json!(line));
    }
    Ok(Value::Object(out))
}

fn read_tokens(fields: &[Value]) -> Result<Value> {
    use std::io::{IsTerminal, Read};
    let mut given = String::new();
    if std::io::stdin().is_terminal() {
        for f in fields {
            let ask = format!("{} ({}…)", s(f, "label"), s(f, "starts"));
            given.push_str(&crate::ops::prompt_secret(&ask)?);
            given.push('\n');
        }
    } else {
        std::io::stdin().take(4096).read_to_string(&mut given)?;
    }
    sorted(fields, &given)
}

pub async fn run(client: &Client, cmd: Cmd, as_json: bool) -> Result<()> {
    let act = |id: String, what: &'static str| async move {
        let view = client
            .post(&format!("/v1/channels/{id}/{what}"), &json!({}))
            .await?;
        print(&view, Some(&id), as_json)
    };
    match cmd {
        Cmd::List => print(&client.get("/v1/channels", &[]).await?, None, as_json),
        Cmd::Setup { channel } => {
            let view = client.get("/v1/channels", &[]).await?;
            let entry = one(&view, &channel)?;
            if as_json {
                println!("{entry}");
                return Ok(());
            }
            let setup = &entry["setup"];
            println!("{}:\n{}\n", s(setup, "link_label"), s(setup, "link"));
            for (i, step) in setup["steps"].as_array().into_iter().flatten().enumerate() {
                println!("{}. {}", i + 1, step.as_str().unwrap_or(""));
            }
            println!("\n{}", s(setup, "warning"));
            println!("\nthen: hearthloom channels connect {channel}");
            Ok(())
        }
        Cmd::Connect { channel, take_over } => {
            let view = client.get("/v1/channels", &[]).await?;
            let fields = one(&view, &channel)?["tokens"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            let tokens = read_tokens(&fields)?;
            let view = client
                .post(
                    &format!("/v1/channels/{channel}/connect"),
                    &json!({"tokens": tokens, "take_over": take_over}),
                )
                .await?;
            print(&view, Some(&channel), as_json)?;
            if !as_json && !s(&view, "said").is_empty() {
                println!("{}", s(&view, "said"));
            }
            if !as_json && one(&view, &channel)?["channel"]["status"] == "connected" {
                println!("next: hearthloom channels pair {channel}");
            }
            Ok(())
        }
        Cmd::Pair { channel, no_wait } => pair(client, &channel, no_wait, as_json).await,
        Cmd::Places { channel } => {
            let found = client
                .get(&format!("/v1/channels/{channel}/places"), &[])
                .await?;
            if as_json {
                println!("{found}");
                return Ok(());
            }
            for p in found["places"].as_array().into_iter().flatten() {
                println!("{}  {}", s(p, "id"), s(p, "name"));
            }
            println!("{}", s(&found, "how"));
            Ok(())
        }
        Cmd::Set { channel, change } => {
            let view = client
                .post(&format!("/v1/channels/{channel}/settings"), &change.body()?)
                .await?;
            print(&view, Some(&channel), as_json)
        }
        Cmd::Answer { channel, to, sees } => {
            let at = format!("/v1/channels/{channel}");
            // what it may look up first: it counts from the first question
            let mut view = match sees.change()? {
                Some(sees) => Some(
                    client
                        .post(&format!("{at}/settings"), &json!({"sees": sees}))
                        .await?,
                ),
                None => None,
            };
            if let Some(to) = to {
                let act = format!("{at}/answer-{to}");
                view = Some(client.post(&act, &json!({})).await?);
            }
            let view = match view {
                Some(view) => view,
                None => client.get("/v1/channels", &[]).await?,
            };
            one(&view, &channel)?;
            print(&view, Some(&channel), as_json)
        }
        Cmd::Test { channel, agent } => {
            let sent = client
                .post(
                    &format!("/v1/channels/{channel}/test"),
                    &json!({"agent": agent}),
                )
                .await?;
            if as_json {
                println!("{sent}");
            } else {
                println!("sent to {}", s(&sent, "place"));
            }
            Ok(())
        }
        Cmd::Pause { channel } => act(channel, "pause").await,
        Cmd::Resume { channel } => act(channel, "resume").await,
        Cmd::Unpair { channel } => act(channel, "unpair").await,
        Cmd::Disconnect { channel, yes } => {
            if !yes {
                bail!("this deletes its tokens from the node that sends; add --yes");
            }
            act(channel, "disconnect").await
        }
    }
}

async fn pair(client: &Client, id: &str, no_wait: bool, as_json: bool) -> Result<()> {
    let made = client
        .post(&format!("/v1/channels/{id}/pair"), &json!({}))
        .await?;
    if as_json {
        println!("{made}");
    } else {
        println!("{}\n{}", s(&made, "code"), s(&made, "how"));
    }
    if no_wait {
        return Ok(());
    }
    loop {
        tokio::time::sleep(Duration::from_secs(2)).await;
        let view = client.get("/v1/channels", &[]).await?;
        let c = &one(&view, id)?["channel"];
        let pairing = &c["pairing"];
        match s(pairing, "state") {
            "listening" => continue,
            "" if c["status"] == "paired" => return print(&view, Some(id), as_json),
            "failed" => bail!("not paired: {}", s(pairing, "why")),
            _ => bail!("the code wasn't used in time: pair again"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_tokens_go_to_their_fields_in_any_order_and_are_never_quoted() {
        let fields = [
            json!({"id": "bot_token", "starts": "xoxb-"}),
            json!({"id": "app_token", "starts": "xapp-"}),
        ];
        let (bot, app) = (format!("{}-a", "xoxb"), format!("{}-b", "xapp"));
        assert_eq!(
            sorted(&fields, &format!("{app}\n\n {bot} \n")).unwrap(),
            json!({"bot_token": bot, "app_token": app})
        );
        let e = sorted(&fields, "hunter2").unwrap_err().to_string();
        assert!(!e.contains("hunter2"), "{e}");
    }

    /// What docs/cli.md shows can be typed as it stands: it parses, and an
    /// agent is named by its id, the only thing the node takes.
    #[test]
    fn test_the_documented_changes_are_taken() {
        use clap::Parser;
        #[derive(Parser)]
        struct Line {
            #[command(subcommand)]
            cmd: Cmd,
        }
        let doc = include_str!("../../../docs/cli.md");
        let mut changes = 0;
        for line in doc
            .lines()
            .chain(include_str!("../../../docs/messaging.md").lines())
        {
            let Some(rest) = line.strip_prefix("hearthloom channels ") else {
                continue;
            };
            let words = rest.split('#').next().unwrap_or("").trim();
            // the list, by itself
            if words.is_empty() {
                continue;
            }
            let words = ["channels"].into_iter().chain(words.split_whitespace());
            let parsed = Line::try_parse_from(words);
            let Cmd::Set { change, .. } = parsed.unwrap_or_else(|e| panic!("{line}: {e}")).cmd
            else {
                continue;
            };
            let body = change.body().unwrap_or_else(|e| panic!("{line}: {e}"));
            changes += 1;
            let senders = body["senders"].as_array().into_iter().flatten();
            let places = body["places"].as_object().into_iter().flatten();
            let named = senders.filter_map(Value::as_str);
            for agent in named.chain(places.map(|(agent, _)| agent.as_str())) {
                assert!(agent.starts_with("ag_"), "{line}: {agent} is no id");
            }
        }
        assert!(changes >= 4, "the examples weren't found");
    }

    #[test]
    fn test_only_what_was_given_is_changed() {
        assert!(Change::default().body().is_err());
        let change = Change {
            memory: Some("none".into()),
            agents: Some("ag_a,ag_b".into()),
            agent_place: vec!["ag_a=C1".into(), "ag_b=".into()],
            quiet: Some("off".into()),
            ..Default::default()
        };
        assert_eq!(
            change.body().unwrap(),
            json!({"clearance": {"memory": "none", "compartments": []},
                "senders": ["ag_a", "ag_b"], "places": {"ag_a": "C1", "ag_b": null},
                "quiet": null})
        );
        let no_zone = Change {
            quiet: Some("22:00-07:00".into()),
            ..Default::default()
        };
        assert!(no_zone.body().is_err());
    }

    #[test]
    fn test_the_lines_say_whether_it_answers() {
        let entry = |answers: Value| {
            json!({"id": "chat", "name": "Chat", "channel": {"status": "paired", "mine": true,
                "answers": answers, "waiting": 0, "failed_today": 0}})
        };
        let off = lines(&entry(json!({"on": false, "kinds": []})), &json!([]));
        assert!(off.contains("answers  off"), "{off}");
        let kinds = json!([{"name": "memories", "level": "on", "by_clearance": true},
            {"name": "notes", "level": "off", "by_clearance": false},
            {"name": "agents and their jobs", "level": "reports", "by_clearance": false}]);
        let on = json!({"on": true, "kinds": kinds, "cant": "No provider here."});
        let on = lines(&entry(on), &json!([]));
        assert!(
            on.contains("answers  on · besides memories: agents and their jobs\n"),
            "{on}"
        );
        assert!(on.contains("No provider here."));
    }

    #[test]
    fn test_the_lines_say_who_answers_in_an_agents_place() {
        let said = |status: &str, answers: Value, more: Value| {
            let mut place = json!({"id": "C1", "name": "#scout", "dm": false});
            for (k, v) in more.as_object().unwrap() {
                place[k] = v.clone();
            }
            let entry = json!({"id": "chat", "name": "Chat", "channel": {"status": status,
                "mine": true, "answers": answers, "places": {"ag_1": place}}});
            let all = lines(&entry, &json!([{"id": "ag_1", "name": "Scout"}]));
            let its = all.lines().find(|l| l.contains("Scout → "));
            its.unwrap().trim().to_string()
        };
        let (on, off) = (json!({"on": true}), json!({"on": false}));
        let cant = json!({"on": true, "cant": "No provider here."});
        let itself = json!({"why": null});
        let shared = json!({"why": "Pilot writes there too, so Ask answers there."});
        for (status, answers, place, says) in [
            ("paired", &on, &itself, " · answers you there"),
            (
                "paired",
                &on,
                &shared,
                " · Pilot writes there too, so Ask answers there.",
            ),
            (
                "paired",
                &off,
                &itself,
                " · doesn't answer: answers are off",
            ),
            ("paused", &on, &itself, " · doesn't answer while paused"),
            ("paired", &cant, &itself, " · can't answer: see below"),
            // a node from before says nothing of it
            ("paired", &on, &json!({}), ""),
        ] {
            let its = said(status, answers.clone(), place.clone());
            assert_eq!(its, format!("Scout → #scout{says}"));
        }
        let dm = json!({"name": "direct messages", "dm": true, "why": "Ask answers there."});
        assert_eq!(said("paired", on, dm), "Scout → direct messages");
    }

    #[test]
    fn test_there_is_no_argument_for_a_token() {
        use clap::Parser;
        for args in [
            vec!["hearthloom", "channels", "connect", "slack", "a-token"],
            vec!["hearthloom", "channels", "connect", "slack", "--token", "x"],
        ] {
            assert!(crate::Cli::try_parse_from(args).is_err());
        }
        assert!(crate::Cli::try_parse_from(["hearthloom", "channels", "connect", "slack"]).is_ok());
    }
}
