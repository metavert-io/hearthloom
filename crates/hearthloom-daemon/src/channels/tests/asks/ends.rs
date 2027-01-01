//! How a question ends when something goes wrong: with the answer, a plain
//! word in its thread, or a problem on the page; never with "Looking…".

use super::*;

const ASKED: &str = "when does the berth contract renew?";
const SAYS: &str = "It renews in March.";

/// It goes wrong so the next times this method is called.
fn goes_wrong(fake: &Fake, method: &str, fails: impl IntoIterator<Item = Fail>) {
    let mut w = fake.world();
    w.fails_at.entry(method.into()).or_default().extend(fails);
}

fn all_well(fake: &Fake) {
    let mut w = fake.world();
    w.fails_at.clear();
    w.fails.clear();
    w.refuses.clear();
}

fn is_over(state: &AppState, ts: &str) -> bool {
    asks_in(state, ts).iter().all(|a| a.state == "done")
}

fn nobody_is_at_it(state: &AppState) -> bool {
    runtime(state).going.lock().unwrap().is_empty()
}

/// The next look at what was left, as if its wait were over.
async fn later(state: &AppState) {
    runtime(state).put_off.lock().unwrap().clear();
    runtime(state).hold.lock().unwrap().clear();
    ask::left_over(state).await;
}

/// Asked, and the model at it.
async fn being_looked_up(fake: &Fake, model: &Model) -> String {
    model.hold();
    model.answers(SAYS);
    let before = model.script.seen_len();
    let ts = fake.writes(OWNER, DM, ASKED, None);
    until("the model", || model.script.seen_len() > before).await;
    ts
}

/// A new start of the node, which remembers only what the store does.
fn restart(state: &AppState, fake: &Fake) {
    set_runtime(state, vec![Arc::new(slack::Slack::new(Some(&fake.base)))]);
}

/// AN OUTAGE WHEN THE ANSWER IS READY: tried for as long as it may take, said
/// on the page meanwhile, and the answer comes. Then nothing is wrong any more.
#[tokio::test]
async fn test_an_answer_outlasts_an_outage() {
    let (state, fake, model, _tmp) = answering().await;
    let ts = being_looked_up(&fake, &model).await;
    goes_wrong(&fake, "conversations.info", vec![Fail::Status(503); 14]);
    model.through.add_permits(1);
    until("the problem", || !problem(&state).is_null()).await;
    dealt_with(&state, &ts, &ts).await;
    assert_eq!(said(&fake), [SAYS]);
    assert_eq!(problem(&state), Value::Null);
}

/// It lasts too long: the page says so, and once it is over, so does the
/// thread, without the model being asked again.
#[tokio::test]
async fn test_an_outage_that_lasts_ends_in_words() {
    let (state, fake, model, _tmp) = answering().await;
    runtime(&state).limits.lock().unwrap().sending = Duration::from_millis(100);
    let ts = being_looked_up(&fake, &model).await;
    goes_wrong(&fake, "conversations.info", vec![Fail::Status(503); 1000]);
    model.through.add_permits(1);
    until("it to be left", || nobody_is_at_it(&state)).await;
    assert!(!problem(&state).is_null());
    assert!(!is_over(&state, &ts));
    later(&state).await;
    assert_eq!(said(&fake), [LOOKING]);
    all_well(&fake);
    later(&state).await;
    let said = said(&fake);
    assert!(
        said.len() == 1 && said[0].contains("couldn't send it"),
        "{said:?}"
    );
    assert!(is_over(&state, &ts));
    assert_eq!(model.script.seen_len(), 1);
    assert_eq!(problem(&state), Value::Null);
}

/// AS LONG AS SLACK SAYS, at the first look at who reads the place too: a
/// question isn't dropped because Slack was busy.
#[tokio::test]
async fn test_a_busy_slack_is_waited_for() {
    let (state, fake, model, _tmp) = answering().await;
    for method in ["conversations.info", "chat.postMessage", "chat.delete"] {
        fake.world().posts.clear();
        goes_wrong(&fake, method, vec![Fail::Rate(1); 2]);
        model.answers(SAYS);
        let began = Instant::now();
        asks(&state, &fake, ASKED).await;
        assert_eq!(said(&fake), [SAYS], "{method}");
        // the sign's wait counts for the answer too
        assert!(began.elapsed() >= Duration::from_secs(2), "{method}");
    }
}

/// THE ANSWER'S OWN SENDING WAS LOST, and the app may not look through the
/// thread: that is the end of it, in words, not "Looking…" for ever. With
/// tokens that are refused it waits for new ones.
#[tokio::test]
async fn test_an_answer_that_cant_be_looked_for_ends_in_words() {
    for (code, revoked) in [
        ("missing_scope", false),
        ("not_allowed_token_type", false),
        ("token_revoked", true),
    ] {
        let (state, fake, model, _tmp) = answering().await;
        let ts = being_looked_up(&fake, &model).await;
        let refusal = ("conversations.replies".to_string(), code.to_string());
        {
            let mut w = fake.world();
            w.refuses.extend([refusal]);
            if revoked {
                (w.refuses).insert("auth.test".into(), code.into());
            }
            w.fails.push_back(Fail::Swallow);
        }
        model.through.add_permits(1);
        until("it to be left or over", || nobody_is_at_it(&state)).await;
        assert!(!problem(&state).is_null(), "{code}");
        assert_eq!(is_over(&state, &ts), !revoked, "{code}");
        let said = said(&fake);
        assert_eq!(said.len(), 2, "{code}: {said:?}");
        assert_eq!(said[0] == LOOKING, revoked, "{code}: {said:?}");
        if revoked {
            all_well(&fake);
            later(&state).await;
            assert!(is_over(&state, &ts));
            assert_eq!(fake.world().posts.len(), 1);
        } else {
            assert!(said[0].contains("can't tell whether"), "{said:?}");
        }
    }
}

/// A wait longer than an answer may take isn't cut short: nothing is asked of
/// Slack before it is over.
#[tokio::test]
async fn test_a_long_wait_is_kept_to() {
    let (state, fake, model, _tmp) = answering().await;
    let ts = being_looked_up(&fake, &model).await;
    goes_wrong(&fake, "conversations.info", [Fail::Rate(3000)]);
    model.through.add_permits(1);
    until("it to be left", || nobody_is_at_it(&state)).await;
    assert!(problem(&state)["why"].to_string().contains("3000 s"));
    let calls = fake.world().calls.len();
    ask::left_over(&state).await;
    assert_eq!(fake.world().calls.len(), calls);
    later(&state).await;
    assert!(is_over(&state, &ts));
    assert_eq!(said(&fake).len(), 1);
}

/// WHAT IS BROKEN IS SAID ON THE PAGE, wherever it was met: at the first look,
/// at the sign, when too many are asked, when the answer goes. Once it is put
/// right the thread has a word too.
#[tokio::test]
async fn test_what_is_broken_is_said_on_the_page() {
    for (method, error, tokens) in [
        ("conversations.info", "token_revoked", true),
        ("conversations.info", "channel_not_found", false),
        ("chat.postMessage", "missing_scope", true),
        ("chat.postMessage", "is_archived", false),
    ] {
        for crowded in [false, true] {
            let (state, fake, model, _tmp) = answering().await;
            if crowded {
                let mut going = runtime(&state).going.lock().unwrap().clone();
                for n in 0..ask::AT_ONCE {
                    going.insert(("slack".into(), DM.into(), n.to_string()), true);
                }
                *runtime(&state).going.lock().unwrap() = going;
            }
            let refusal = (method.to_string(), error.to_string());
            fake.world().refuses.extend([refusal]);
            let ts = fake.writes(OWNER, DM, ASKED, None);
            until("the problem", || !problem(&state).is_null()).await;
            assert_eq!(problem(&state)["tokens"], tokens, "{method} {error}");
            runtime(&state).going.lock().unwrap().clear();
            assert_eq!(model.script.seen_len(), 0);
            all_well(&fake);
            later(&state).await;
            let said = said(&fake);
            assert!(said.len() == 1 && said[0].contains("cut off"), "{said:?}");
            assert!(is_over(&state, &ts));
        }
    }
}

/// NOBODY LISTENS because Slack is out of reach: the page says so while it
/// lasts, and no longer.
#[tokio::test]
async fn test_a_receiver_out_of_reach_says_so() {
    let (state, fake, _model, _tmp) = answering().await;
    act(&state, "slack", "answer-off").unwrap();
    until("the socket to close", || fake.world().open() == 0).await;
    let slack = slack::Slack::new(Some(&fake.base)).quick();
    let rt = set_runtime(&state, vec![Arc::new(slack)]);
    rt.limits.lock().unwrap().away = Duration::from_millis(20);
    goes_wrong(&fake, "apps.connections.open", vec![Fail::Status(503); 12]);
    act(&state, "slack", "answer-on").unwrap();
    until("the problem", || !problem(&state).is_null()).await;
    until("the receiver", || fake.world().open() == 1).await;
    until("no problem", || problem(&state).is_null()).await;
    asks(&state, &fake, ASKED).await;
}

/// THE ANSWER IS SENT ONCE: taken by Slack and its answer lost, it is looked
/// for, by this run and by the next.
#[tokio::test]
async fn test_an_answer_that_may_have_arrived_is_looked_for() {
    for (fail, restarts, says) in [
        (Fail::Swallow, false, SAYS),
        (Fail::Status(503), false, SAYS),
        (Fail::Swallow, true, SAYS),
        // it never came, and what it said isn't made again
        (Fail::Status(503), true, "couldn't send it"),
    ] {
        let (state, fake, model, _tmp) = answering().await;
        let ts = being_looked_up(&fake, &model).await;
        if restarts {
            runtime(&state).limits.lock().unwrap().sending = Duration::ZERO;
        }
        fake.world().fails.push_back(fail.clone());
        model.through.add_permits(1);
        if restarts {
            until("it to be left", || nobody_is_at_it(&state)).await;
            assert_eq!(asks_in(&state, &ts)[0].state, "sending");
            restart(&state, &fake);
            ask::left_over(&state).await;
        } else {
            dealt_with(&state, &ts, &ts).await;
        }
        let said = said(&fake);
        assert!(
            said.len() == 1 && said[0].contains(says),
            "{fail:?} {said:?}"
        );
        assert!(is_over(&state, &ts));
        assert_eq!(model.script.seen_len(), 1);
    }
}

/// While it can't be looked for, it isn't sent again.
#[tokio::test]
async fn test_an_answer_isnt_sent_again_unlooked_for() {
    let (state, fake, model, _tmp) = answering().await;
    runtime(&state).limits.lock().unwrap().sending = Duration::from_millis(100);
    let ts = being_looked_up(&fake, &model).await;
    fake.world().fails.push_back(Fail::Swallow);
    goes_wrong(
        &fake,
        "conversations.replies",
        vec![Fail::Status(503); 1000],
    );
    model.through.add_permits(1);
    until("it to be left", || nobody_is_at_it(&state)).await;
    later(&state).await;
    assert_eq!(said(&fake), [LOOKING, SAYS]);
    all_well(&fake);
    later(&state).await;
    assert_eq!(said(&fake), [SAYS]);
    assert!(is_over(&state, &ts));
}

/// A node that stopped between the answer and the sign's end takes the sign
/// away, and says nothing more.
#[tokio::test]
async fn test_only_the_sign_is_left_to_go() {
    let (state, fake, model, _tmp) = answering().await;
    runtime(&state).limits.lock().unwrap().sending = Duration::ZERO;
    let ts = being_looked_up(&fake, &model).await;
    goes_wrong(&fake, "chat.delete", [Fail::Status(503)]);
    model.through.add_permits(1);
    until("it to be left", || nobody_is_at_it(&state)).await;
    assert_eq!(said(&fake), [LOOKING, SAYS]);
    restart(&state, &fake);
    ask::left_over(&state).await;
    assert_eq!(said(&fake), [SAYS]);
    assert!(is_over(&state, &ts));
}

/// THE SIGN GOES, or says something else: never both it and the answer.
#[tokio::test]
async fn test_the_sign_goes_one_way_or_another() {
    let (state, fake, model, _tmp) = answering().await;
    for (fail, left) in [
        (Fail::Error("message_not_found".into()), LOOKING),
        (Fail::Error("cant_delete_message".into()), "See below."),
        (Fail::Status(503), ""),
        (Fail::Swallow, ""),
    ] {
        fake.world().posts.clear();
        goes_wrong(&fake, "chat.delete", [fail.clone()]);
        model.answers(SAYS);
        asks(&state, &fake, ASKED).await;
        let want: Vec<&str> = [left, SAYS].into_iter().filter(|s| !s.is_empty()).collect();
        // (the first is Slack saying it is gone: this stand-in kept it)
        assert_eq!(said(&fake), want, "{fail:?}");
    }
}

/// The sign's own sending was lost, and it is there: found, and taken away,
/// by this run and after a restart.
#[tokio::test]
async fn test_a_sign_nobody_knows_of_goes_too() {
    for restarts in [false, true] {
        let (state, fake, model, _tmp) = answering().await;
        fake.world().fails.push_back(Fail::Swallow);
        let ts = being_looked_up(&fake, &model).await;
        assert_eq!(said(&fake), [LOOKING]);
        assert_eq!(asks_in(&state, &ts)[0].sign, None);
        if restarts {
            restart(&state, &fake);
            ask::left_over(&state).await;
        } else {
            model.through.add_permits(1);
            dealt_with(&state, &ts, &ts).await;
        }
        let said = said(&fake);
        assert!(said.len() == 1 && said[0] != LOOKING, "{said:?}");
    }
}

/// Slack won't take the answer as it is: where to read it, instead. Nor that:
/// the page says so and the sign too.
#[tokio::test]
async fn test_an_answer_slack_wont_take_says_where_it_is() {
    for times in [1, 2] {
        let (state, fake, model, _tmp) = answering().await;
        let ts = being_looked_up(&fake, &model).await;
        let refused = Fail::Error("invalid_blocks".into());
        fake.world().fails.extend(vec![refused; times]);
        model.through.add_permits(1);
        dealt_with(&state, &ts, &ts).await;
        let said = said(&fake);
        assert!(
            said.len() == 1 && said[0].contains("couldn't send it"),
            "{said:?}"
        );
        assert_eq!(problem(&state).is_null(), times == 1);
    }
}

/// Unpaired or disconnected while it looked: no word more, and no sign left.
#[tokio::test]
async fn test_nothing_is_left_where_it_was_unpaired() {
    for what in ["unpair", "disconnect"] {
        let (state, fake, model, _tmp) = answering().await;
        being_looked_up(&fake, &model).await;
        act(&state, "slack", what).unwrap();
        model.through.add_permits(1);
        until("the sign to go", || fake.world().posts.is_empty()).await;
        until("its end", || nobody_is_at_it(&state)).await;
        assert!(fake.world().posts.is_empty(), "{what}");
    }
}

/// THE TIME LIMIT: a provider that never answers ends in a plain word.
#[tokio::test]
async fn test_an_answer_has_a_time_limit() {
    let ours = crate::rlm::AskLimits::channel();
    assert_eq!(ours.deadline, Some(Duration::from_secs(90)));
    let (state, fake, model, _tmp) = answering().await;
    {
        let rt = runtime(&state);
        let mut limits = rt.limits.lock().unwrap();
        assert_eq!(limits.ask.deadline, ours.deadline);
        limits.ask.deadline = Some(Duration::from_millis(400));
        limits.ask.answer_reserve = Duration::from_millis(100);
    }
    model.hold();
    let began = Instant::now();
    asks(&state, &fake, ASKED).await;
    assert!(began.elapsed() < Duration::from_secs(4));
    let said = said(&fake);
    assert!(said.len() == 1 && said[0] != LOOKING, "{said:?}");
}

/// A REPLY TO A TEST is in a thread the bot began, in a private channel too.
#[tokio::test]
async fn test_a_reply_to_a_test_is_answered() {
    let (state, fake, model, _tmp) = answering().await;
    settings(&state, "slack", &json!({"place": "C0SCOUT"}))
        .await
        .unwrap();
    test(&state, "slack", None).await.unwrap();
    let root = root_of_last(&fake);
    model.answers(SAYS);
    let ts = fake.writes(OWNER, "C0SCOUT", ASKED, Some(&root));
    dealt_with(&state, &root, &ts).await;
    assert_eq!(said(&fake).last().unwrap(), SAYS);
}

/// SOMEONE WHO LEFT AGAIN is no problem any more once an answer went there.
#[tokio::test]
async fn test_an_answer_that_went_ends_the_problem() {
    let (state, fake, _model, _tmp) = answering().await;
    settings(&state, "slack", &json!({"place": "C0SCOUT"}))
        .await
        .unwrap();
    test(&state, "slack", None).await.unwrap();
    let root = root_of_last(&fake);
    let joins = |others: &[&str]| {
        let people = [BOT_USER, OWNER].iter().chain(others);
        let people = people.map(|p| p.to_string()).collect();
        fake.world().channels.get_mut("C0SCOUT").unwrap().1 = people;
    };
    joins(&["U0OTHER"]);
    let ts = fake.writes(OWNER, "C0SCOUT", ASKED, Some(&root));
    dealt_with(&state, &root, &ts).await;
    assert!(problem(&state)["why"].to_string().contains("1 other"));
    joins(&[]);
    let ts = fake.writes(OWNER, "C0SCOUT", ASKED, Some(&root));
    dealt_with(&state, &root, &ts).await;
    assert_eq!(problem(&state), Value::Null);
}

/// PAIRED AGAIN while paused, it answers what is asked from then on; and the
/// code may come as a block of code.
#[tokio::test]
async fn test_pairing_again_answers_nothing_of_before() {
    let (state, fake, model, _tmp) = answering().await;
    act(&state, "slack", "pause").unwrap();
    until("the socket to close", || fake.world().open() == 0).await;
    let ts = fake.writes(OWNER, DM, ASKED, None);
    let missed = fake.world().heard.last().unwrap().clone();
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let code = pair(&state, "slack").await.unwrap();
    until("the pairing's socket", || fake.world().open() == 1).await;
    let code = code["code"].as_str().unwrap();
    let block = json!({"blocks": [{"type": "rich_text", "elements": [
        {"type": "rich_text_preformatted", "elements": [{"type": "text", "text": code}]}]}]});
    fake.writes_more(OWNER, DM, &format!("```{code}```"), None, block);
    until("paired again", || !row(&state, "slack").paused).await;
    until("the end of it", || {
        runtime(&state).pairing.lock().unwrap().is_empty()
    })
    .await;
    until("its socket to close", || fake.world().open() == 0).await;
    ask::settle(&state).unwrap();
    until("the receiver", || fake.world().open() == 1).await;
    fake.event(missed);
    asks(&state, &fake, "the one that counts, please").await;
    assert_eq!(model.script.seen_len(), 1);
    assert!(asks_in(&state, &ts).is_empty());
}

/// WHAT WAS READ IN PLACE is judged again as the vault and the rules are when
/// the answer goes. What can't be told then isn't sent.
#[tokio::test(flavor = "multi_thread")]
async fn test_what_was_read_in_place_is_judged_again() {
    for what in [
        "nothing",
        "rule",
        "vault",
        "gone",
        "rewritten",
        "off",
        "kept out",
    ] {
        for asked in [json!({"id": "or:shelf:fern.txt"}), json!({"query": "fern"})] {
            let (state, fake, model, tmp) = answering().await;
            let folder = tmp.path().join("shelf");
            std::fs::create_dir_all(&folder).unwrap();
            let file = folder.join("fern.txt");
            std::fs::write(&file, "the fern is kept in the greenhouse").unwrap();
            let config = json!({"mount": folder.to_string_lossy(), "magic": false});
            let can = ["search".into(), "fetch".into()];
            (state.store)
                .register_virtual_source(&owner(), "shelf", "hearthfs", &config, &can)
                .unwrap();
            let sees = json!({"sees": {"origin": "on"}});
            settings(&state, "slack", &sees).await.unwrap();
            model.script.queue(&[
                json!({"calls": [{"tool": "origin", "args": asked}]}),
                json!({"answer": "In the greenhouse.", "citations": []}),
            ]);
            model.hold();
            let ts = fake.writes(OWNER, DM, "where is it kept, please?", None);
            until("the model", || model.script.seen_len() == 1).await;
            model.through.add_permits(1);
            until("its second round", || model.script.seen_len() == 2).await;
            assert!(
                model.asked()[1].contains("greenhouse"),
                "{}",
                model.asked()[1]
            );
            let rule = || state.store.add_privacy_rule(&owner(), "term", "greenhouse");
            match what {
                "rule" => drop(rule().unwrap()),
                "vault" => {
                    let mut draft = hearthloom_core::ingest::EpisodeDraft {
                        source: "shelf".into(),
                        source_ref: "fern.txt".into(),
                        kind: "file".into(),
                        title: "fern".into(),
                        body: "the fern".into(),
                        event_time: EventTime::parse_rfc3339(
                            "2026-11-02T10:00:00Z",
                            TimeUncertainty::Exact,
                        )
                        .unwrap(),
                        trust: "self".into(),
                        scope: None,
                        entities: vec![],
                        edges: vec![],
                    };
                    draft.scope = Some("private".into());
                    let batch = IngestBatch {
                        actor: "human:dashboard".into(),
                        session_id: None,
                        episodes: vec![draft],
                    };
                    state.store.apply_batch(&state.home, &batch).unwrap();
                }
                "gone" => std::fs::remove_file(&file).unwrap(),
                "rewritten" => {
                    std::fs::write(&file, "nothing to see").unwrap();
                    rule().unwrap();
                }
                "off" => {
                    let sees = json!({"sees": {"origin": "off"}});
                    settings(&state, "slack", &sees).await.unwrap();
                }
                "kept out" => {
                    let less = json!({"clearance": {"memory": "compartments",
                        "compartments": ["area:work"]}});
                    settings(&state, "slack", &less).await.unwrap();
                }
                _ => {}
            }
            model.through.add_permits(1);
            dealt_with(&state, &ts, &ts).await;
            let said = said(&fake);
            let sent = said == ["In the greenhouse."];
            assert_eq!(sent, what == "nothing", "{what} {asked}: {said:?}");
            assert!(sent || said[0].contains("changed while"), "{said:?}");
        }
    }
}

/// ONE LOADER OF THE TOKENS: whoever asks at once gets the same ones, and
/// what was deleted or replaced meanwhile doesn't come back.
#[tokio::test(flavor = "multi_thread")]
async fn test_tokens_are_loaded_once_and_never_put_back() {
    let (state, _fake, _model, _tmp) = answering().await;
    let rt = runtime(&state);
    let at_once = |also: &(dyn Fn() + Sync)| -> Vec<Option<Tokens>> {
        let gate = std::sync::Barrier::new(9);
        std::thread::scope(|s| {
            let load = || {
                gate.wait();
                tokens_of(&state, "slack")
            };
            let all: Vec<_> = (0..8).map(|_| s.spawn(load)).collect();
            gate.wait();
            also();
            all.into_iter().map(|t| t.join().unwrap()).collect()
        })
    };
    for _ in 0..30 {
        rt.tokens.lock().unwrap().clear();
        let all = at_once(&|| {});
        assert!(all[0].is_some() && all.iter().all(|t| *t == all[0]));
    }
    for _ in 0..30 {
        rt.tokens.lock().unwrap().clear();
        let new = Tokens::check(rt.adapters[0].tokens(), &tokens()).unwrap();
        at_once(&|| save_tokens(&state, "slack", &new).unwrap());
        let entered = rt.entered.load(Ordering::Relaxed);
        assert_eq!(rt.tokens.lock().unwrap()["slack"].1, entered);
    }
    let sealed = std::fs::read(sealed_path(&state, "slack")).unwrap();
    let gone = |c: &mut MessagingChannel| {
        c.closed = true;
        Ok(())
    };
    (state.store)
        .channel_change(
            &owner(),
            "slack",
            &here(&state),
            "test",
            (false, None),
            gone,
        )
        .unwrap();
    for _ in 0..30 {
        std::fs::write(sealed_path(&state, "slack"), &sealed).unwrap();
        rt.tokens.lock().unwrap().clear();
        at_once(&|| forget_tokens(&state, "slack").unwrap());
        assert!(rt.tokens.lock().unwrap().is_empty());
    }
}

/// WHAT A CHANNEL IS CLEARED FOR CAN'T BE TOLD: then it is shown nothing, of
/// any kind, and a key limited so reads nothing.
#[tokio::test]
async fn test_a_limit_that_cant_be_told_stays_shut() {
    let (state, _fake, _model, _tmp) = answering().await;
    let choices = json!({"clearance": {"memory": "compartments", "compartments": ["project:Pier"]},
        "sees": {"agents": "on", "usage": "on"}});
    settings(&state, "slack", &choices).await.unwrap();
    let sees = || {
        let access = crate::agents::clearance::access_for_answers(&state, &row(&state, "slack"));
        access.live.sees.any()
    };
    let claims = hearthloom_core::store::ApiKeyClaims {
        id: "k".into(),
        name: "a key".into(),
        scopes: vec!["read".into()],
        grants: Some(serde_json::from_value(json!({"compartments": ["project:Pier"]})).unwrap()),
    };
    let refused = || {
        let access = crate::agents::clearance::key_access(&state, &claims);
        matches!(access.reads, crate::agents::clearance::KeyReads::Refused(_))
    };
    assert!(sees() && !refused());
    // this test's own throwaway file
    let db = rusqlite::Connection::open(state.home.db_path()).unwrap();
    db.execute_batch("ALTER TABLE entities RENAME COLUMN name TO named")
        .unwrap();
    assert!(!sees());
    assert!(refused());
}
