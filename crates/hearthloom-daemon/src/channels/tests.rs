//! From a run to the owner's channel, against a stand-in for Slack
//! (fake_slack.rs) and a second provider (mock.rs). No test talks to anyone.

use axum::http::StatusCode;
use hearthloom_core::store::{AgentIn, AgentRow, LogFilter, Store};
use tower::ServiceExt;

use super::fake_slack::{app_token, bot_token, made_up, Fail, Fake, BOT_USER, DM, OWNER, TEAM};
use super::mock::Mock;
use super::*;

fn state() -> (AppState, tempfile::TempDir) {
    let tmp = tempfile::tempdir().unwrap();
    let home = hearthloom_core::paths::Home::at(tmp.path().join("home"));
    home.init().unwrap();
    let state = AppState {
        store: Arc::new(Store::open(&home.db_path()).unwrap()),
        home,
        embedder: None,
        llm: None,
        auth_locked: Default::default(),
        bus: Default::default(),
        killswitch: Default::default(),
        running: Default::default(),
    };
    state.store.vault_unlock(5);
    (state, tmp)
}

fn new_agent(state: &AppState, name: &str) -> AgentRow {
    let new = AgentIn {
        name: name.into(),
        harness: "claude_code".into(),
        config: json!({}),
        enabled: Some(true),
    };
    let agent = state.store.save_agent(&owner(), None, &new).unwrap();
    // starts too, which are off until asked for
    let every = json!({"moments": ["started", "finished", "didnt_finish", "needs_you"]});
    let comms = state.store.agent_comms_set(&owner(), &agent.id, &every);
    comms.unwrap();
    agent
}

fn begins(state: &AppState, agent: &AgentRow, what: &str, sensitive: bool) -> String {
    let store = &state.store;
    let task = store
        .create_agent_task(
            &owner(),
            None,
            Some(&agent.id),
            what,
            what,
            &[],
            None,
            sensitive,
        )
        .unwrap();
    store
        .start_agent_task_run(&owner(), &task.id, "claude_code", None, None)
        .unwrap();
    task.id
}

/// A whole run, and its report.
fn runs(state: &AppState, agent: &AgentRow, what: &str, says: &str) -> String {
    let id = begins(state, agent, what, false);
    crate::agents::report(state, &id, true, says).unwrap();
    id
}

/// The whole loop's work, as if every wait were over.
async fn send(state: &AppState) {
    runtime(state).hold.lock().unwrap().clear();
    deliver::tick(state).await.unwrap();
}

fn tokens() -> Value {
    json!({"bot_token": bot_token(), "app_token": app_token()})
}

async fn until(what: &str, mut done: impl FnMut() -> bool) {
    for _ in 0..1000 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("waited too long: {what}");
}

fn row(state: &AppState, id: &str) -> MessagingChannel {
    state.store.channel(id).unwrap().unwrap()
}

/// Connected and paired with a stand-in for Slack, and cleared for all.
async fn with_slack() -> (AppState, Fake, tempfile::TempDir) {
    let (state, tmp) = state();
    let fake = Fake::start(0).await;
    set_runtime(&state, vec![Arc::new(slack::Slack::new(Some(&fake.base)))]);
    connect(&state, "slack", &tokens(), false).await.unwrap();
    let code = pair(&state, "slack").await.unwrap();
    until("a socket", || fake.world().opened > 0).await;
    fake.direct(OWNER, code["code"].as_str().unwrap());
    until("pairing", || row(&state, "slack").person.is_some()).await;
    until("the answer", || fake.world().posts.len() == 1).await;
    settings(&state, "slack", &json!({"clearance": {"memory": "all"}}))
        .await
        .unwrap();
    fake.world().posts.clear();
    (state, fake, tmp)
}

async fn with_mock() -> (AppState, Arc<Mock>, tempfile::TempDir) {
    let (state, tmp) = state();
    let mock = Arc::new(Mock::new());
    set_runtime(&state, vec![Arc::new(mock.clone())]);
    connect(&state, "mock", &json!({"key": "mk-invented-1"}), false)
        .await
        .unwrap();
    let code = pair(&state, "mock").await.unwrap();
    mock.writes("me", code["code"].as_str().unwrap()).await;
    until("pairing", || row(&state, "mock").person.is_some()).await;
    until("the answer", || mock.titles().len() == 1).await;
    settings(&state, "mock", &json!({"clearance": {"memory": "all"}}))
        .await
        .unwrap();
    mock.sent.lock().unwrap().clear();
    (state, mock, tmp)
}

/// What the page says became of the newest message.
fn said_of(state: &AppState, moment: &str) -> Vec<Value> {
    let which = LogFilter {
        moment: Some(moment.into()),
        ..Default::default()
    };
    let page = crate::agents::agent_log::list(state, &which, 50, 0).unwrap();
    page["messages"][0]["delivery"].as_array().unwrap().clone()
}

/// THE WHOLE WAY: a code pairs the one who sends it; a run is one thread,
/// its end shown in the place too; and the page says it was sent.
#[tokio::test]
async fn test_a_run_becomes_one_thread_of_the_owners() {
    let (state, fake, _tmp) = with_slack().await;
    let scout = new_agent(&state, "Scout");
    runs(
        &state,
        &scout,
        "count the boats",
        "DONE. Twelve <!channel> boats.",
    );
    assert_eq!(said_of(&state, "finished")[1]["state"], "waiting");
    send(&state).await;
    let posts = fake.world().posts.clone();
    assert_eq!(posts.len(), 2, "{posts:#?}");
    assert!(posts.iter().all(|p| p["channel"] == DM));
    assert!(posts[0]["thread_ts"].is_null());
    assert_eq!(posts[1]["thread_ts"], posts[0]["ts"]);
    assert_eq!(posts[1]["reply_broadcast"], true);
    // an agent's words are plain text, never Slack's markup
    let words = posts[1]["blocks"].as_array().unwrap().iter();
    let said = words
        .clone()
        .find(|b| b.to_string().contains("Twelve"))
        .unwrap();
    assert_eq!(said["text"]["type"], "plain_text");
    send(&state).await;
    assert_eq!(fake.world().posts.len(), 2);
    let went = said_of(&state, "finished");
    assert_eq!(
        (&went[1]["state"], &went[1]["label"]),
        (&json!("sent"), &json!("Sent to Slack"))
    );
}

/// Only the right code pairs, from this workspace, once; a wrong one is
/// never answered; Slack's refresh of the socket loses nothing.
#[tokio::test]
async fn test_only_the_code_pairs_and_only_once() {
    let (state, _tmp) = state();
    let fake = Fake::start(0).await;
    set_runtime(&state, vec![Arc::new(slack::Slack::new(Some(&fake.base)))]);
    connect(&state, "slack", &tokens(), false).await.unwrap();
    assert_eq!(
        view(&state).unwrap()["channels"][0]["channel"]["status"],
        "connected"
    );
    let old = pair(&state, "slack").await.unwrap();
    until("a socket", || fake.world().opened > 0).await;
    let code = pair(&state, "slack").await.unwrap();
    until("another", || fake.world().opened > 1).await;
    let code = code["code"].as_str().unwrap().to_string();
    fake.direct("U0OTHER", "hello?");
    fake.direct("U0OTHER", old["code"].as_str().unwrap());
    fake.event(
        json!({"type": "message", "channel_type": "group", "channel": "C0TEAM",
        "user": "U0OTHER", "text": code}),
    );
    fake.event(
        json!({"type": "message", "channel_type": "im", "channel": DM,
        "user": "U0OTHER", "text": code, "team": "T0ELSEWHERE"}),
    );
    until("the acks", || fake.world().acks.len() >= 4).await;
    assert!(row(&state, "slack").person.is_none());
    assert!(fake.world().posts.is_empty());
    let opened = fake.world().opened;
    fake.say(json!({"type": "disconnect", "reason": "refresh_requested"}));
    until("a new socket", || fake.world().opened > opened).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    // however it is typed
    fake.direct(
        OWNER,
        &format!(" {} ", code.to_lowercase().replace('-', " ")),
    );
    until("pairing", || row(&state, "slack").person.is_some()).await;
    let c = row(&state, "slack");
    assert_eq!(
        (
            c.person.as_deref(),
            c.dm.as_str(),
            c.workspace.as_str(),
            c.bot.as_str()
        ),
        (Some(OWNER), DM, TEAM, BOT_USER)
    );
    // nothing is shown until the owner says so
    assert_eq!(c.clearance.memory, MemoryLevel::None);
    until("the listener's end", || {
        runtime(&state).pairing.lock().unwrap().is_empty()
    })
    .await;
    fake.direct("U0OTHER", &code);
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(row(&state, "slack").person.as_deref(), Some(OWNER));
}

/// Guessing ends the code, and says so.
#[tokio::test]
async fn test_a_code_ends_after_too_many_guesses() {
    let (state, _tmp) = state();
    let mock = Arc::new(Mock::new());
    set_runtime(&state, vec![Arc::new(mock.clone())]);
    let key = json!({"key": "mk-invented-1"});
    connect(&state, "mock", &key, false).await.unwrap();
    let code = pair(&state, "mock").await.unwrap();
    for n in 0..WRONG_CODES {
        mock.writes("them", &format!("GUESS{n}")).await;
    }
    until("the end", || {
        view(&state).unwrap()["channels"][0]["channel"]["pairing"]["state"] == "failed"
    })
    .await;
    mock.writes("me", code["code"].as_str().unwrap()).await;
    assert!(row(&state, "mock").person.is_none());
    // codes don't repeat, and have none of the letters taken for others
    let codes: std::collections::BTreeSet<String> = (0..200).map(|_| new_code()).collect();
    assert_eq!(codes.len(), 200);
    assert!(codes
        .iter()
        .all(|c| c.len() == 8 && !c.contains(['0', 'O', '1', 'I', 'L'])));
}

/// Asked to wait, it waits; what may have arrived is looked for before it is
/// sent again, so a lost answer or a restart sends nothing twice.
#[tokio::test]
async fn test_a_rate_limit_and_a_lost_answer_send_it_once() {
    let (state, fake, _tmp) = with_slack().await;
    let scout = new_agent(&state, "Scout");
    fake.world().fails.push_back(Fail::Rate(1));
    crate::agents::agent_log::tell(&state, &scout, "the page is down", "").unwrap();
    deliver::tick(&state).await.unwrap();
    assert!(fake.world().posts.is_empty());
    assert!(runtime(&state).held("slack"));
    let calls = fake.world().calls.len();
    deliver::tick(&state).await.unwrap();
    assert_eq!(fake.world().calls.len(), calls, "asked while told to wait");
    assert!(said_of(&state, "note")[1]["why"]
        .as_str()
        .unwrap()
        .contains("wait 1 s"));
    tokio::time::sleep(Duration::from_millis(2100)).await;
    deliver::tick(&state).await.unwrap();
    assert_eq!(fake.world().posts.len(), 1);

    // taken, and the answer lost
    fake.world().fails.push_back(Fail::Swallow);
    crate::agents::agent_log::tell(&state, &scout, "up again", "").unwrap();
    send(&state).await;
    assert_eq!(fake.world().posts.len(), 2);
    // a restart: nothing in memory is left
    set_runtime(&state, vec![Arc::new(slack::Slack::new(Some(&fake.base)))]);
    tokio::time::sleep(Duration::from_millis(6100)).await;
    send(&state).await;
    assert_eq!(fake.world().posts.len(), 2);
    assert_eq!(said_of(&state, "note")[1]["state"], "sent");

    // not taken, and no telling: looked for, then sent
    fake.world().fails.push_back(Fail::Status(503));
    crate::agents::agent_log::tell(&state, &scout, "down once more", "").unwrap();
    send(&state).await;
    tokio::time::sleep(Duration::from_millis(6100)).await;
    send(&state).await;
    send(&state).await;
    let posts = fake.world().posts.clone();
    let last = posts.iter().filter(|p| p.to_string().contains("once more"));
    assert_eq!((posts.len(), last.count()), (3, 1));
}

/// A message Slack refuses fails alone, with why; refused tokens hold
/// everything and say so, without a word of the token.
#[tokio::test]
async fn test_a_refused_message_fails_alone_and_refused_tokens_hold_all() {
    let (state, fake, _tmp) = with_slack().await;
    let scout = new_agent(&state, "Scout");
    fake.world()
        .fails
        .push_back(Fail::Error("msg_too_long".into()));
    crate::agents::agent_log::tell(&state, &scout, "a long one", "").unwrap();
    send(&state).await;
    let went = said_of(&state, "note");
    assert_eq!(went[1]["state"], "failed", "{went:?}");
    fake.world().revoked = true;
    crate::agents::agent_log::tell(&state, &scout, "the next", "").unwrap();
    send(&state).await;
    // the last look at who reads the place still counts: say it is old
    runtime(&state).audience.lock().unwrap().clear();
    send(&state).await;
    let shown = view(&state).unwrap()["channels"][0]["channel"].clone();
    assert!(!shown["problem"]["why"].is_null(), "{shown}");
    assert_eq!(shown["waiting"], 1);
    fake.world().revoked = false;
    send(&state).await;
    let shown = view(&state).unwrap()["channels"][0]["channel"].clone();
    assert!(shown["problem"].is_null());
    assert_eq!(shown["waiting"], 0);
}

/// Where someone else can read, nothing is sent: not chosen, and not once
/// they came later; it goes on when they left.
#[tokio::test]
async fn test_nothing_is_sent_where_anyone_else_reads() {
    let (state, fake, _tmp) = with_slack().await;
    let scout = new_agent(&state, "Scout");
    let to = |place: &str| json!({"places": {scout.id.clone(): place}});
    let no = settings(&state, "slack", &to("C0TEAM")).await.unwrap_err();
    assert!(no.to_string().contains("1 other person"), "{no}");
    assert!(settings(&state, "slack", &to("C0NONE")).await.is_err());
    settings(&state, "slack", &to("C0SCOUT")).await.unwrap();
    crate::agents::agent_log::tell(&state, &scout, "first", "").unwrap();
    send(&state).await;
    assert_eq!(fake.world().posts[0]["channel"], "C0SCOUT");

    let members = |people: &[&str]| {
        let people = people.iter().map(|p| p.to_string()).collect();
        fake.world().channels.get_mut("C0SCOUT").unwrap().1 = people;
        runtime(&state).audience.lock().unwrap().clear();
    };
    members(&[BOT_USER, OWNER, "U0OTHER"]);
    crate::agents::agent_log::tell(&state, &scout, "second", "").unwrap();
    send(&state).await;
    assert_eq!(fake.world().posts.len(), 1);
    assert!(test(&state, "slack", Some(&scout.id)).await.is_err());
    // both notes can be of one second: either can be listed first
    let page = crate::agents::agent_log::list(&state, &LogFilter::default(), 50, 0).unwrap();
    assert!(page.to_string().contains("other person"), "{page:#}");
    members(&[BOT_USER, OWNER]);
    send(&state).await;
    assert_eq!(fake.world().posts.len(), 2);
}

/// WHAT IT MAY SHOW is the clearance's, asked as it is sent: none is a line
/// and a link; the vault's says nothing at all, not even that there is one.
#[tokio::test]
async fn test_what_it_may_not_show_is_a_line_and_the_vaults_nothing() {
    let (state, mock, _tmp) = with_mock().await;
    let scout = new_agent(&state, "Scout");
    let cleared = |memory: Value| json!({ "clearance": memory });
    settings(&state, "mock", &cleared(json!({"memory": "none"})))
        .await
        .unwrap();
    runs(&state, &scout, "count the boats", "DONE. Twelve boats.");
    let secret = begins(&state, &scout, "count the rings", true);
    crate::agents::report(&state, &secret, true, "DONE. Three rings.").unwrap();
    send(&state).await;
    let sent = mock.sent.lock().unwrap().clone();
    assert_eq!(sent.len(), 2, "{sent:#?}");
    for (_, _, m) in &sent {
        assert!(m.about.is_none() && m.text.is_none(), "{m:?}");
        assert_eq!(m.without_link, "Open it in Hearthloom to read it.");
    }
    assert_eq!(sent[1].2.title, "Scout finished");
    // the owner, with the vault open, is told where it wasn't sent, and
    // nothing of it was counted while it waited
    assert_eq!(state.store.outbox_counts("mock").unwrap().0, 0);

    // a report of the owner's work, to a channel cleared for another area
    let only = |area: &str| cleared(json!({"memory": "compartments", "compartments": [area]}));
    settings(&state, "mock", &only("source:git")).await.unwrap();
    mock.sent.lock().unwrap().clear();
    runs(&state, &scout, "count the oars", "DONE. Nine oars.");
    send(&state).await;
    let sent = mock.sent.lock().unwrap().clone();
    assert!(sent.iter().all(|(_, _, m)| m.text.is_none()), "{sent:#?}");
    settings(&state, "mock", &cleared(json!({"memory": "all"})))
        .await
        .unwrap();
    mock.sent.lock().unwrap().clear();
    runs(&state, &scout, "count the oars", "DONE. Nine oars.");
    send(&state).await;
    let sent = mock.sent.lock().unwrap().clone();
    assert_eq!(sent.last().unwrap().2.text.as_deref(), Some("Nine oars."));
    assert!(
        settings(&state, "mock", &cleared(json!({"memory": "vault"})))
            .await
            .is_err()
    );
}

/// A report put in the vault while its message waited goes no further.
#[tokio::test]
async fn test_what_went_into_the_vault_while_it_waited_isnt_sent() {
    let (state, mock, _tmp) = with_mock().await;
    let scout = new_agent(&state, "Scout");
    let run = runs(&state, &scout, "count the boats", "DONE. Twelve boats.");
    state.store.outbox_fill("mock", &here(&state)).unwrap();
    let saved = state.store.agent_task_report(&run).unwrap().unwrap();
    state
        .store
        .set_episode_scopes(&owner(), &[saved.episode_id], "private")
        .unwrap();
    send(&state).await;
    assert!(!mock.titles().iter().any(|t| t.contains("finished")));
}

/// Pausing, quiet hours, and who sends.
#[tokio::test]
async fn test_a_pause_drops_and_quiet_hours_wait() {
    let (state, mock, _tmp) = with_mock().await;
    let scout = new_agent(&state, "Scout");
    let tell = |text: &str| crate::agents::agent_log::tell(&state, &scout, text, "").unwrap();
    // an hour around now, wherever that is on the clock
    let at = |hours: i64| {
        (chrono::Utc::now() + chrono::Duration::hours(hours))
            .format("%H:%M")
            .to_string()
    };
    let quiet = json!({"quiet": {"from": at(-1), "to": at(1), "tz": "UTC"}});
    settings(&state, "mock", &quiet).await.unwrap();
    tell("in the night");
    send(&state).await;
    assert!(mock.titles().is_empty());
    assert!(said_of(&state, "note")[1]["why"]
        .as_str()
        .unwrap()
        .starts_with("quiet hours until"));
    settings(&state, "mock", &json!({"quiet": null}))
        .await
        .unwrap();
    send(&state).await;
    assert_eq!(mock.titles(), ["A note from Scout"]);

    tell("before the pause");
    act(&state, "mock", "pause").unwrap();
    assert!(test(&state, "mock", None).await.is_err());
    tell("during it");
    tokio::time::sleep(Duration::from_millis(1100)).await;
    act(&state, "mock", "resume").unwrap();
    send(&state).await;
    assert_eq!(mock.titles().len(), 1);
    settings(&state, "mock", &json!({"senders": []}))
        .await
        .unwrap();
    tell("from one that doesn't send");
    send(&state).await;
    assert_eq!(mock.titles().len(), 1);
    for wrong in [
        json!({}),
        json!({"senders": ["ag_nobody"]}),
        json!({"quiet": {"from": "22:00", "to": "07:00", "tz": "Mars"}}),
        json!({"colour": "red"}),
    ] {
        assert!(settings(&state, "mock", &wrong).await.is_err(), "{wrong}");
    }
}

/// Hours over midnight, in their own time zone.
#[test]
fn test_quiet_hours_are_read_in_their_time_zone() {
    let quiet = QuietHours {
        from: "22:00".into(),
        to: "07:00".into(),
        tz: "Europe/Paris".into(),
    };
    let at = |t: &str| quiet_until(&quiet, t.parse().unwrap()).is_some();
    // Paris is two hours ahead in July
    assert!(at("2026-07-01T20:30:00Z") && at("2026-07-02T04:59:00Z"));
    assert!(!at("2026-07-01T19:30:00Z") && !at("2026-07-02T05:00:00Z"));
}

/// Unpaired, it sends nothing; disconnected, the tokens are gone from the
/// disk. They are in no view, error, page for another node or plain file.
#[tokio::test]
async fn test_the_tokens_stay_sealed_and_go_with_a_disconnect() {
    let (state, fake, tmp) = with_slack().await;
    let scout = new_agent(&state, "Scout");
    let secret = |text: &str| text.contains("invented");
    let file = sealed_path(&state, "slack");
    assert!(!secret(&String::from_utf8_lossy(
        &std::fs::read(&file).unwrap()
    )));
    assert!(!secret(&view(&state).unwrap().to_string()));
    assert!(!secret(
        &state.store.channels_since("", 100).unwrap().to_string()
    ));
    assert!(!secret(&format!(
        "{:?}",
        tokens_of(&state, "slack").unwrap()
    )));
    let database = std::fs::read(state.home.db_path()).unwrap();
    assert!(!secret(&String::from_utf8_lossy(&database)));
    for bad in [
        json!({"bot_token": bot_token()}),
        json!({"bot_token": app_token(), "app_token": bot_token()}),
        json!({"bot_token": format!("{}-other", made_up("xoxb")), "app_token": app_token()}),
    ] {
        let e = connect(&state, "slack", &bad, false).await.unwrap_err();
        assert!(!secret(&format!("{e:?}")), "{e:?}");
    }
    // one that was refused changed nothing
    assert!(row(&state, "slack").sends());

    act(&state, "slack", "unpair").unwrap();
    crate::agents::agent_log::tell(&state, &scout, "to no one", "").unwrap();
    send(&state).await;
    assert!(fake.world().posts.is_empty());
    assert!(test(&state, "slack", None).await.is_err());
    assert!(file.exists());
    act(&state, "slack", "disconnect").unwrap();
    assert!(!file.exists());
    assert!(tokens_of(&state, "slack").is_none());
    assert!(view(&state).unwrap()["channels"][0]["channel"].is_null());
    assert!(pair(&state, "slack").await.is_err());
    drop(tmp);
}

/// ONE NODE SENDS: another has to be told to take it over, and the one that
/// had it then deletes its tokens and sends nothing.
#[tokio::test]
async fn test_taking_it_over_ends_the_other_node() {
    let (a, mock, _ta) = with_mock().await;
    let (b, _tb) = state();
    set_runtime(&b, vec![Arc::new(mock.clone())]);
    let sync = |from: &AppState, to: &AppState| {
        let page = from.store.channels_since("", 500).unwrap();
        to.store.channels_apply(&page).unwrap();
    };
    sync(&a, &b);
    let key = json!({"key": "mk-invented-1"});
    assert!(act(&b, "mock", "pause").is_err());
    assert!(connect(&b, "mock", &key, false).await.is_err());
    connect(&b, "mock", &key, true).await.unwrap();
    assert!(row(&b, "mock").sends());
    sync(&b, &a);
    let scout = new_agent(&a, "Scout");
    crate::agents::agent_log::tell(&a, &scout, "hello", "").unwrap();
    send(&a).await;
    assert!(mock.titles().is_empty());
    assert!(!sealed_path(&a, "mock").exists());
    let waits = said_of(&a, "note");
    assert_eq!(waits[1]["state"], "waiting");
    assert!(waits[1]["why"].as_str().unwrap().ends_with("sends it"));
}

/// The way back is a link where the node has an address, words where not,
/// and no key of anyone's leaves in a report.
#[tokio::test]
async fn test_a_message_links_back_and_carries_no_key() {
    let (state, _mock, _tmp) = with_mock().await;
    let scout = new_agent(&state, "Scout");
    let key = format!("sk-ant-api03-{}", "a1B2".repeat(20));
    let run = runs(
        &state,
        &scout,
        "find it",
        &format!("DONE. It is {key} there."),
    );
    let c = row(&state, "mock");
    let _base = crate::oauth::enter_test_base(Some(Some("https://hearth.example".into())));
    let deliver::Say::This(m) = deliver::say(&state, &c, &format!("al_{run}_end")).unwrap() else {
        panic!("nothing said");
    };
    assert!(!m.text.as_deref().unwrap().contains(&key), "{m:?}");
    assert_eq!(
        m.link.as_ref().unwrap().0,
        format!("https://hearth.example/#/agents/{}/messages", scout.id)
    );
}

/// The routes are the owner's: no other key reaches one, what lets more out
/// needs the vault open, and stopping doesn't.
#[tokio::test]
async fn test_only_the_owner_reaches_the_channels() {
    let (state, _mock, _tmp) = with_mock().await;
    let mint = |name: &str, scopes: &[&str]| {
        let scopes: Vec<String> = scopes.iter().map(|s| s.to_string()).collect();
        let made = state
            .store
            .create_api_key_scoped(&owner(), name, &scopes, None, None);
        made.unwrap().1
    };
    let admin = mint("cli", &["admin"]);
    let others = [
        mint("helper", &["read", "write", "ingest", "peer", "mcp"]),
        mint("friend:ann", &["friend"]),
        mint("pager", &["notify"]),
    ];
    let call = |method: &str, path: &str, secret: &str| {
        let request = axum::http::Request::builder()
            .method(method)
            .uri(format!("/v1/channels{path}"))
            .header("authorization", format!("Bearer {secret}"))
            .header("content-type", "application/json")
            .body(axum::body::Body::from("{}"))
            .unwrap();
        let app = crate::http::router(state.clone());
        async move { app.oneshot(request).await.unwrap().status() }
    };
    let changes = ["connect", "pair", "settings", "resume"];
    let stops = ["test", "pause", "unpair", "disconnect"];
    for other in &others {
        assert_eq!(call("GET", "", other).await, StatusCode::FORBIDDEN);
        assert_eq!(
            call("GET", "/mock/places", other).await,
            StatusCode::FORBIDDEN
        );
        for what in changes.iter().chain(&stops) {
            let got = call("POST", &format!("/mock/{what}"), other).await;
            assert_eq!(got, StatusCode::FORBIDDEN, "{what}");
        }
    }
    state.store.vault_lock();
    assert_eq!(call("GET", "", &admin).await, StatusCode::OK);
    for what in changes {
        let got = call("POST", &format!("/mock/{what}"), &admin).await;
        assert_eq!(got, StatusCode::FORBIDDEN, "{what}");
    }
    for what in stops {
        let got = call("POST", &format!("/mock/{what}"), &admin).await;
        assert_eq!(got, StatusCode::OK, "{what}");
    }
    assert_eq!(
        call("POST", "/mock/pause", &admin).await,
        StatusCode::BAD_REQUEST
    );
}
