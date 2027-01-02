//! A task's line and its note through the router: what the owner gets, and
//! what each key may see and change of it.

use axum::http::StatusCode;
use hearthloom_core::store::{enter_viewer, Access, Actor, KeyGrants, Store};
use serde_json::{json, Value};
use tower::ServiceExt;

use crate::AppState;

const LONG: &str = "Plan the harbour trip. Ask Priya which boat she wants, then book it for the \
                    first weekend of March, or the second if it rains.\n\nBring the blue box and the spare rope.";

struct World {
    state: AppState,
    app: axum::Router,
    /// The owner's key, vault shut.
    owner: String,
    /// The owner's key, vault open.
    open: String,
    _tmp: tempfile::TempDir,
}

fn me() -> Actor {
    Actor::new("human:owner")
}

fn world() -> World {
    let tmp = tempfile::tempdir().unwrap();
    let home = hearthloom_core::paths::Home::at(tmp.path());
    home.init().unwrap();
    let state = AppState {
        store: std::sync::Arc::new(Store::open(&home.db_path()).unwrap()),
        home,
        embedder: None,
        llm: None,
        auth_locked: Default::default(),
        bus: Default::default(),
        killswitch: Default::default(),
        running: Default::default(),
    };
    let key = |name: &str| {
        let admin = ["admin".to_string()];
        (state.store)
            .create_api_key_scoped(&me(), name, &admin, None, None)
            .unwrap()
    };
    let (_, owner) = key("shut");
    let (row, open) = key("open");
    {
        let _open = enter_viewer(&format!("key:{}", row.id));
        state.store.vault_unlock(5);
    }
    World {
        app: crate::http::router(state.clone()),
        state,
        owner,
        open,
        _tmp: tmp,
    }
}

impl World {
    async fn call(&self, key: &str, method: &str, uri: &str, body: Value) -> (StatusCode, Value) {
        let request = axum::http::Request::builder()
            .method(method)
            .uri(uri)
            .header("authorization", format!("Bearer {key}"))
            .header("content-type", "application/json")
            .body(axum::body::Body::from(body.to_string()))
            .unwrap();
        let response = self.app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    async fn get(&self, key: &str, uri: &str) -> Value {
        let (status, body) = self.call(key, "GET", uri, json!({})).await;
        assert_eq!(status, StatusCode::OK, "{uri}: {body}");
        body
    }

    async fn post(&self, key: &str, uri: &str, mut body: Value) -> Value {
        body["actor"] = json!("human:dashboard");
        let (status, body) = self.call(key, "POST", uri, body).await;
        assert_eq!(status, StatusCode::OK, "{uri}: {body}");
        body
    }

    async fn refused(&self, key: &str, uri: &str, mut body: Value) -> (StatusCode, String) {
        body["actor"] = json!("human:dashboard");
        let (status, body) = self.call(key, "POST", uri, body).await;
        assert!(!status.is_success(), "{uri}: {body}");
        (status, body["error"].as_str().unwrap_or("").to_string())
    }

    fn scopes(&self, name: &str, scopes: &[&str]) -> String {
        let scopes: Vec<String> = scopes.iter().map(|s| s.to_string()).collect();
        (self.state.store)
            .create_api_key_scoped(&me(), name, &scopes, None, None)
            .unwrap()
            .1
    }

    fn grants(&self, name: &str, tasks: Access, notes: Access) -> String {
        let grants = KeyGrants {
            tasks,
            notes,
            ..Default::default()
        };
        (self.state.store)
            .create_api_key_scoped(&me(), name, &[], None, Some(&grants))
            .unwrap()
            .1
    }

    /// The row of a list.
    async fn row(&self, key: &str, id: &str) -> Value {
        let list = self.get(key, "/v1/tasks").await;
        let rows = list["tasks"].as_array().unwrap();
        rows.iter().find(|t| t["id"] == id).cloned().unwrap()
    }
}

fn uri(made: &Value) -> String {
    format!("/v1/tasks/{}", made["id"].as_str().unwrap())
}

#[tokio::test]
async fn test_a_long_description_becomes_a_line_and_a_note() {
    let w = world();
    let made = w
        .post(&w.owner, "/v1/tasks", json!({"description": LONG}))
        .await;
    assert_eq!(made["line"], "Plan the harbour trip");
    assert_eq!(made["split"], true);
    assert_eq!(made["note"]["state"], "here");
    assert_eq!(made["note"]["writer"], "owner");
    let text = made["note"]["text"].as_str().unwrap();
    assert!(text.starts_with("Ask Priya which boat"), "{text}");

    let id = made["id"].as_str().unwrap();
    let row = w.row(&w.owner, id).await;
    assert_eq!(row["line"], made["line"]);
    assert_eq!(
        row["note"],
        json!({"state": "here", "id": made["note"]["id"]})
    );
    assert_eq!(row["linked_note"], made["note"]["id"]);

    // both: the rest of the text stands before the note that was sent
    let both = json!({"description": LONG, "note": "Ring the harbour first."});
    let both = w.post(&w.owner, "/v1/tasks", both).await;
    let text = both["note"]["text"].as_str().unwrap();
    assert!(text.ends_with("spare rope.\n\nRing the harbour first."));

    // a note beside a short line moves nothing; neither does a line alone
    let short = json!({"description": "Call Priya", "note": "About the boat."});
    let short = w.post(&w.owner, "/v1/tasks", short).await;
    assert_eq!(
        (&short["split"], &short["note"]["text"]),
        (&json!(false), &json!("About the boat."))
    );
    let bare = w
        .post(&w.owner, "/v1/tasks", json!({"description": "Call"}))
        .await;
    assert_eq!(
        (&bare["split"], &bare["note"]),
        (&json!(false), &Value::Null)
    );

    // a note alone is no task
    let (status, why) = w
        .refused(&w.owner, "/v1/tasks", json!({"note": "About the boat."}))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(why.contains("needs a line"), "{why}");
}

#[tokio::test]
async fn test_opening_a_task_gives_its_note_and_counts_no_look_at_it() {
    let w = world();
    let made = w
        .post(&w.owner, "/v1/tasks", json!({"description": LONG}))
        .await;
    for _ in 0..2 {
        let one = w.get(&w.owner, &uri(&made)).await;
        assert_eq!(one["note"], made["note"]);
        assert_eq!(one["line"], made["line"]);
        assert_eq!(one["rest"], Value::Null);
        assert_eq!(one["task"]["id"], made["id"]);
    }
    let notes = w.state.store.list_notes(None, 10).unwrap();
    assert_eq!(notes[0].views, 0);
    let (status, _) = w
        .call(&w.owner, "GET", "/v1/tasks/tk_none", json!({}))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // what stands beside it is still the owner's own list
    assert!(w.get(&w.owner, "/v1/tasks/deleted").await["deleted"].is_array());
}

#[tokio::test]
async fn test_a_note_is_changed_only_as_it_was_read() {
    let w = world();
    let made = w
        .post(&w.owner, "/v1/tasks", json!({"description": "Call Priya"}))
        .await;
    let task = uri(&made);
    let say = |text: &str, version: Value| json!({"note": {"text": text, "version": version}});

    let first = w
        .post(&w.owner, &task, say("About the boat.", Value::Null))
        .await;
    assert_eq!(first["line"], "Call Priya");
    let v1 = first["note"]["version"].clone();
    let second = w
        .post(&w.owner, &task, say("About the harbour.", v1.clone()))
        .await;
    assert_eq!(second["note"]["text"], "About the harbour.");
    assert_ne!(second["note"]["version"], v1);

    // another page still shows the first: nothing of its change is kept
    let mut late = say("About the rope.", v1);
    late["description"] = json!("Call Ada");
    let (status, why) = w.refused(&w.owner, &task, late).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(why, "Its note was changed since you opened it.");
    let now = w.get(&w.owner, &task).await;
    assert_eq!(
        (&now["line"], &now["note"]),
        (&json!("Call Priya"), &second["note"])
    );

    // nor of one whose status can't be
    let mut odd = say("Gone?", second["note"]["version"].clone());
    odd["status"] = json!("done");
    w.refused(&w.owner, &task, odd).await;
    assert_eq!(w.get(&w.owner, &task).await["note"], second["note"]);

    // the line alone leaves the note; a longer one goes before it
    let line = w
        .post(&w.owner, &task, json!({"description": "Call Ada"}))
        .await;
    assert_eq!(line["note"]["text"], "About the harbour.");
    let more = w.post(&w.owner, &task, json!({"description": LONG})).await;
    assert_eq!(more["split"], true);
    let text = more["note"]["text"].as_str().unwrap();
    assert!(text.starts_with("Ask Priya") && text.ends_with("\n\nAbout the harbour."));

    // taken off
    let off = json!({"note": {"text": null, "version": more["note"]["version"]}});
    assert_eq!(w.post(&w.owner, &task, off).await["note"], Value::Null);
    assert_eq!(
        w.row(&w.owner, made["id"].as_str().unwrap()).await["note"],
        Value::Null
    );
}

/// A row from before shows its other words as its note, version 0, and an old
/// client that sends the whole text back loses nothing.
#[tokio::test]
async fn test_a_long_row_from_before() {
    let w = world();
    let old = || {
        (w.state.store)
            .add_task(
                &me(),
                "plain",
                LONG,
                None,
                None,
                "one-time",
                "personal",
                None,
                None,
                &[],
            )
            .unwrap()
    };
    let (a, b) = (old(), old());
    assert_eq!(
        w.row(&w.owner, &a).await["note"],
        json!({"state": "here", "id": null})
    );
    let task = format!("/v1/tasks/{a}");
    let one = w.get(&w.owner, &task).await;
    assert_eq!(
        (&one["note"]["id"], &one["note"]["version"]),
        (&Value::Null, &json!(0))
    );
    let edit = json!({"note": {"text": "Only the rope.", "version": 0}});
    let now = w.post(&w.owner, &task, edit).await;
    assert_eq!(
        (&now["line"], &now["note"]["text"]),
        (&json!("Plan the harbour trip"), &json!("Only the rope."))
    );

    // unchanged words with a date: as it was; changed ones: split, none lost
    let whole = w.get(&w.owner, &format!("/v1/tasks/{b}")).await["task"]["description"].clone();
    let task = format!("/v1/tasks/{b}");
    let same = json!({"description": whole, "remind_at": "2027-03-01T12:00:00Z"});
    assert_eq!(w.post(&w.owner, &task, same).await["note"]["version"], 0);
    let longer = format!("{} And the map.", whole.as_str().unwrap());
    let now = w
        .post(&w.owner, &task, json!({"description": longer}))
        .await;
    assert_eq!(now["line"], "Plan the harbour trip");
    let text = now["note"]["text"].as_str().unwrap();
    assert!(text.contains("blue box") && text.ends_with("And the map."));
}

#[tokio::test]
async fn test_a_key_that_may_not_read_notes_sees_no_sign_of_one() {
    let w = world();
    let made = w
        .post(&w.owner, "/v1/tasks", json!({"description": LONG}))
        .await;
    let bare = w
        .post(&w.owner, "/v1/tasks", json!({"description": "Call"}))
        .await;
    let key = w.grants("helper", Access::Write, Access::None);
    let list = w.get(&key, "/v1/tasks").await;
    assert!(!list.to_string().contains("linked_note") && !list.to_string().contains("nt_"));
    for id in [&made["id"], &bare["id"]] {
        let row = w.row(&key, id.as_str().unwrap()).await;
        assert_eq!(row["note"], Value::Null);
    }
    let one = w.get(&key, &uri(&made)).await;
    assert_eq!(one["note"], Value::Null);
    assert!(
        !one.to_string().contains("Priya") && !one.to_string().contains("nt_"),
        "{one}"
    );

    // it can't change one, and isn't told whether there is one
    let edit = json!({"note": {"text": "Mine now", "version": null}});
    let there = w.refused(&key, &uri(&made), edit.clone()).await;
    let none = w.refused(&key, &uri(&bare), edit).await;
    assert_eq!(there.0, StatusCode::FORBIDDEN);
    assert_eq!(there, none);

    // words too long for the line stay in the task: the owner's note is as it
    // was, and still the owner's
    let long = json!({"description": "Plan the lake trip. Take the train at nine in the morning, \
                                      then the small ferry, and be back at the house before it gets dark."});
    let now = w.post(&key, &uri(&made), long).await;
    assert_eq!(
        (&now["line"], &now["note"]),
        (&json!("Plan the lake trip"), &Value::Null)
    );
    let mine = w.get(&w.owner, &uri(&made)).await;
    assert_eq!(
        (&mine["note"]["text"], &mine["note"]["writer"]),
        (&made["note"]["text"], &json!("owner"))
    );
    assert!(mine["rest"].as_str().unwrap().contains("small ferry"));

    // its own long task keeps every word, as an agent's
    let own = w
        .post(&key, "/v1/tasks", json!({"description": LONG}))
        .await;
    assert_eq!((&own["split"], &own["note"]), (&json!(true), &Value::Null));
    let own = w.get(&w.owner, &uri(&own)).await;
    assert_eq!(own["note"]["writer"], "agent");
    assert!(own["note"]["text"].as_str().unwrap().contains("blue box"));
}

/// Who may call the routes, and what each gets of the note.
#[tokio::test]
async fn test_what_each_key_gets_of_a_task() {
    let w = world();
    let made = w
        .post(&w.owner, "/v1/tasks", json!({"description": LONG}))
        .await;
    let task = uri(&made);
    for key in [
        w.scopes("reader", &["read"]),
        w.grants("both", Access::Read, Access::Read),
    ] {
        let one = w.get(&key, &task).await;
        assert_eq!(one["note"], made["note"]);
        assert!(one["task"].get("linked_note").is_none());
        let (status, _) = w
            .call(&key, "POST", &task, json!({"actor": "human:x"}))
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }
    for key in [
        w.scopes("writer", &["write"]),
        w.scopes("pager", &["notify"]),
        w.scopes("friend:ann", &["friend"]),
        w.grants("notes only", Access::None, Access::Write),
    ] {
        let (status, _) = w.call(&key, "GET", &task, json!({})).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    // a key that writes and can't read is told only what it sent
    let writer = w.scopes("writer two", &["write"]);
    let moved = w.post(&writer, &task, json!({"status": "backlog"})).await;
    let nothing = json!({"id": made["id"], "line": null, "rest": null, "note": null,
                         "split": false});
    assert_eq!(moved, nothing);
    let long = format!("{LONG} And the map.");
    let now = w.post(&writer, &task, json!({"description": long})).await;
    assert_eq!(
        (&now["line"], &now["note"], &now["split"]),
        (&json!("Plan the harbour trip"), &Value::Null, &json!(true))
    );
    // its words are in the note, which isn't the owner's own any more
    let mine = w.get(&w.owner, &task).await;
    assert_eq!(mine["note"]["writer"], "agent");

    // attaching a note is the owner's
    let other = w
        .post(
            &w.owner,
            "/v1/notes",
            json!({"title": "Boats", "body": "Three."}),
        )
        .await;
    let attach = json!({"note_id": other["id"]});
    let both = w.grants("all", Access::Write, Access::Write);
    for key in [&writer, &both] {
        let (status, _) = w.refused(key, &task, attach.clone()).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }
    let now = w.post(&w.owner, &task, attach).await;
    assert_eq!(
        (&now["note"]["id"], &now["note"]["text"]),
        (&other["id"], &json!("Three."))
    );
    let (status, _) = w
        .refused(&w.owner, &task, json!({"note_id": "nt_none"}))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // a change that is refused leaves the note it has
    let new = json!({"title": "Oars", "body": "Nine."});
    let third = w.post(&w.owner, "/v1/notes", new).await;
    let with = json!({"note_id": third["id"], "status": "somewhere"});
    w.refused(&w.owner, &task, with).await;
    assert_eq!(w.get(&w.owner, &task).await["note"]["id"], other["id"]);
}

/// An area-limited key gets the note only inside its areas.
#[tokio::test]
async fn test_a_note_outside_a_keys_areas_isnt_there() {
    let w = world();
    let new = json!({"description": "Call the clinic", "note": "About the results.",
                     "scope": "work"});
    let made = w.post(&w.owner, "/v1/tasks", new).await;
    let grants = KeyGrants {
        tasks: Access::Write,
        notes: Access::Write,
        areas: Some(vec!["work".into()]),
        ..Default::default()
    };
    let (_, key) = (w.state.store)
        .create_api_key_scoped(&me(), "work only", &[], None, Some(&grants))
        .unwrap();
    assert_eq!(w.get(&key, &uri(&made)).await["note"], made["note"]);
    let note = format!("/v1/notes/{}", made["note"]["id"].as_str().unwrap());
    let move_it = json!({"scope": "health", "version": made["note"]["version"]});
    w.post(&w.owner, &note, move_it).await;
    let one = w.get(&key, &uri(&made)).await;
    assert_eq!(one["note"], Value::Null);
    assert!(!one.to_string().contains("nt_") && !one.to_string().contains("results"));
    let row = w.row(&key, made["id"].as_str().unwrap()).await;
    assert_eq!(row["note"], Value::Null);
}

/// A privacy rule can put the note in the vault while it is written: the
/// answer says that and no more, and nobody is told its words.
#[tokio::test]
async fn test_a_note_that_lands_in_the_vault() {
    let w = world();
    (w.state.store)
        .add_privacy_rule(&me(), "term", "orchid")
        .unwrap();
    let new = json!({"description": "Call Priya", "note": "About the orchid."});
    let made = w.post(&w.owner, "/v1/tasks", new.clone()).await;
    assert_eq!(made["line"], "Call Priya");
    assert_eq!(made["note"], json!({"state": "vault"}));
    let row = w.row(&w.owner, made["id"].as_str().unwrap()).await;
    assert_eq!(row["note"], json!({"state": "vault"}));
    assert_eq!(
        w.get(&w.open, &uri(&made)).await["note"]["text"],
        "About the orchid."
    );

    // with the vault shut it can't be changed; what is typed isn't lost
    let edit = json!({"note": {"text": "Never mind", "version": null}});
    let (status, why) = w.refused(&w.owner, &uri(&made), edit.clone()).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(
        why,
        "Its note is in your vault. Unlock the vault to change it."
    );
    let long = w
        .post(&w.owner, &uri(&made), json!({"description": LONG}))
        .await;
    assert_eq!(
        (&long["split"], &long["note"]),
        (&json!(false), &json!({"state": "vault"}))
    );
    assert!(long["rest"].as_str().unwrap().contains("blue box"));

    // an edit moves one there too
    let plain = json!({"description": "Water it", "note": "On Mondays."});
    let plain = w.post(&w.owner, "/v1/tasks", plain).await;
    let edit = json!({"note": {"text": "The orchid too.", "version": plain["note"]["version"]}});
    let now = w.post(&w.owner, &uri(&plain), edit).await;
    assert_eq!(now["note"], json!({"state": "vault"}));

    // a key never learns that there is one
    let key = w.grants("all", Access::Write, Access::Write);
    let theirs = w.post(&key, "/v1/tasks", new).await;
    assert_eq!(theirs["note"], Value::Null);
    for made in [&made, &theirs] {
        let one = w.get(&key, &uri(made)).await;
        assert_eq!(one["note"], Value::Null);
        assert!(!one.to_string().contains("orchid") && !one.to_string().contains("nt_"));
    }
    let edit = json!({"note": {"text": "Never mind", "version": null}});
    let (_, why) = w.refused(&key, &uri(&made), edit).await;
    assert!(!why.contains("vault"), "{why}");

    // a task made in the vault with the vault shut is still answered for
    let hidden = json!({"description": "See the doctor", "note": "At nine.", "scope": "private"});
    let hidden = w.post(&w.owner, "/v1/tasks", hidden).await;
    assert_eq!(
        (&hidden["line"], &hidden["note"]),
        (&json!("See the doctor"), &json!({"state": "vault"}))
    );
    let (status, _) = w.call(&w.owner, "GET", &uri(&hidden), json!({})).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn test_a_note_that_isnt_here_yet() {
    // it was made on another node, and only the task has arrived
    let (there, w) = (world(), world());
    let made = there
        .post(&there.owner, "/v1/tasks", json!({"description": LONG}))
        .await;
    let (from, to) = (&there.state, &w.state);
    let mut sent = from.store.export_operational(&from.home).unwrap();
    sent["notes_index"] = json!([]);
    to.store.apply_operational(&to.home, &sent).unwrap();
    assert_eq!(
        w.get(&w.owner, &uri(&made)).await["note"],
        json!({"state": "missing"})
    );
    let edit = json!({"note": {"text": "x", "version": null}});
    let (status, why) = w.refused(&w.owner, &uri(&made), edit).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(why, "Its note isn't on this computer yet.");
    let key = w.scopes("reader", &["read"]);
    assert_eq!(w.get(&key, &uri(&made)).await["note"], Value::Null);
}

/// A note written for a task becomes its note when it has none, and only when
/// the writer may write tasks.
#[tokio::test]
async fn test_a_new_note_for_a_task() {
    let w = world();
    let made = w
        .post(&w.owner, "/v1/tasks", json!({"description": "Call Priya"}))
        .await;
    let new = json!({"title": "Learned", "body": "She likes boats.", "linked_task": made["id"]});
    let notes = w.grants("notes only", Access::None, Access::Write);
    w.post(&notes, "/v1/notes", new.clone()).await;
    assert_eq!(w.get(&w.owner, &uri(&made)).await["note"], Value::Null);

    // one that a privacy rule takes to the vault is still its note
    (w.state.store)
        .add_privacy_rule(&me(), "term", "orchid")
        .unwrap();
    let other = w
        .post(&w.owner, "/v1/tasks", json!({"description": "Water it"}))
        .await;
    let hidden = json!({"title": "Orchid", "linked_task": other["id"]});
    w.post(&w.owner, "/v1/notes", hidden).await;
    assert_eq!(
        w.get(&w.owner, &uri(&other)).await["note"],
        json!({"state": "vault"})
    );

    let first = w.post(&w.owner, "/v1/notes", new.clone()).await;
    w.post(&w.owner, "/v1/notes", new).await;
    assert_eq!(
        w.get(&w.owner, &uri(&made)).await["note"]["id"],
        first["id"],
        "the second takes nobody's place"
    );

    // among the notes, those of tasks still to be done can be left out
    let titles = |list: Value| -> Vec<Value> {
        let notes = list["notes"].as_array().unwrap().clone();
        notes.into_iter().map(|n| n["id"].clone()).collect()
    };
    let all = titles(w.get(&w.owner, "/v1/notes").await);
    let beside = titles(w.get(&w.owner, "/v1/notes?tasks=no").await);
    assert_eq!((all.len(), beside.len()), (3, 2));
    assert!(all.contains(&first["id"]) && !beside.contains(&first["id"]));
    w.post(&w.owner, &format!("{}/complete", uri(&made)), json!({}))
        .await;
    let beside = titles(w.get(&w.owner, "/v1/notes?tasks=no&limit=3").await);
    assert!(beside.contains(&first["id"]));
}

/// A goal's note is asked for by the goal's name: it is the goal's, and the
/// goal says so.
#[tokio::test]
async fn test_a_goals_note_is_the_goals() {
    let w = world();
    let goal = json!({"name": "garden", "query": "garden retreat"});
    w.post(&w.owner, "/v1/intents", goal).await;
    let named = |list: Value| list["intents"][0]["primary_note"].clone();
    let note = json!({"title": "garden, goal notes", "primary_for": "garden"});
    let note = w.post(&w.owner, "/v1/notes", note).await;
    let said = named(w.get(&w.owner, "/v1/intents").await);
    assert_eq!(said[0], note["id"]);

    // the other way to say so, and one that names nothing
    let other = w
        .post(&w.owner, "/v1/notes", json!({"title": "Beds"}))
        .await;
    let primary = format!("/v1/notes/{}/primary", other["id"].as_str().unwrap());
    w.post(&w.owner, &primary, json!({"subject": "garden"}))
        .await;
    let said = named(w.get(&w.owner, "/v1/intents").await);
    assert_eq!(said[0], other["id"]);
    let (status, _) = w
        .refused(&w.owner, &primary, json!({"subject": "no such thing"}))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // one in the vault isn't named, and isn't put aside by another
    let hide = json!({"scope": "private", "version": 1});
    let uri = format!("/v1/notes/{}", other["id"].as_str().unwrap());
    w.post(&w.owner, &uri, hide).await;
    assert_eq!(named(w.get(&w.owner, "/v1/intents").await), Value::Null);
    let more = json!({"title": "garden again", "primary_for": "garden"});
    let (status, why) = w.refused(&w.owner, "/v1/notes", more).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(why.contains("in your vault"), "{why}");
    let said = named(w.get(&w.open, "/v1/intents").await);
    assert_eq!(said[0], other["id"]);
}
