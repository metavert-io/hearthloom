//! A TASK'S NOTE ON ITS WAY TO AN AGENT (daemon `agents/given_note.rs`): the
//! one read that may put its text in front of one, the label that text
//! carries from then on (`GIVEN_NOTE`), and whether it may still be shown.
//!
//! The owner gives the note with the task, so it goes even to an agent that
//! is cleared for none of the record. It gives that agent no read of the note
//! by its id, nor of any other: the label passes in a brief and nowhere else
//! (`flow_check`). THE VAULT STILL NEVER REACHES AN AGENT: a note put away
//! after it was given, or gone, is private when its label is read again.

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension};
use serde_json::{json, Value};

use super::notes::NoteWriter;
use super::{ContentLabel, NoteText, Store};
use crate::paths::Home;

/// The kind of label the text of a task's note carries in a brief.
pub const GIVEN_NOTE: &str = "given_note";

/// Where a note that was given stands now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GivenStands {
    Here,
    Vault,
    Deleted,
    /// This node doesn't hold it, or not yet.
    Missing,
}

impl ContentLabel {
    /// The note of a task, given with it: which one, its area then, and who
    /// wrote it. Never a word of it.
    pub fn given_note(id: &str, area: &str, writer: NoteWriter) -> Self {
        ContentLabel {
            kind: GIVEN_NOTE.into(),
            // the owner chose to send it, whoever wrote it
            outside: false,
            what: Some("the task's note".into()),
            ..ContentLabel::note(id, area, writer)
        }
    }
}

/// Is a note that one of these labels names put away, or gone? SQL over a
/// task's `brief_labels`, 0 or 1; labels that can't be read count as such.
pub(super) fn put_away_sql(labels: &str) -> String {
    format!(
        "CASE WHEN {labels} IS NULL THEN 0 WHEN NOT json_valid({labels}) THEN 1 ELSE EXISTS (
            SELECT 1 FROM json_each({labels}) label
             WHERE json_extract(label.value, '$.kind') = '{GIVEN_NOTE}'
               AND NOT EXISTS (SELECT 1 FROM notes_index n
                                WHERE n.id = json_extract(label.value, '$.id') AND n.kind = 'note'
                                  AND n.status != 'deleted' AND n.scope != 'private')) END"
    )
}

/// An approval's card for a viewer whose vault is shut (`open` false): what
/// the agent would be told is left out once its note is put away.
pub(super) fn close_brief(card: &mut Value, open: bool) {
    let closed = !open && card["brief_closed"] == json!(true);
    card["brief_closed"] = json!(closed);
    if closed {
        card["brief"] = Value::Null;
    }
}

fn stands(conn: &Connection, id: &str) -> Result<GivenStands> {
    let row: Option<(String, String, String)> = conn
        .query_row(
            "SELECT scope, status, kind FROM notes_index WHERE id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    Ok(match row {
        None => GivenStands::Missing,
        Some((_, status, _)) if status == "deleted" => GivenStands::Deleted,
        Some((scope, _, kind)) if scope == "private" || kind != "note" => GivenStands::Vault,
        Some(_) => GivenStands::Here,
    })
}

impl Store {
    /// THE TEXT OF A TASK'S NOTE, TO HAND TO AN AGENT, as it is now: only
    /// while the task names it, and never one in the vault, whoever asks and
    /// however open their vault is. The reader's own areas don't count: the
    /// owner gave it. Its row and its words are read under one lock, so its
    /// version is that of its words.
    pub fn note_to_give(
        &self,
        home: &Home,
        task_id: &str,
        note_id: &str,
    ) -> Result<Option<NoteText>> {
        let conn = self.lock();
        if stands(&conn, note_id)? != GivenStands::Here {
            return Ok(None);
        }
        conn.query_row(
            "SELECT n.title, n.path, n.version, n.scope, n.origin FROM notes_index n
             JOIN tasks t ON t.linked_note = n.id WHERE n.id = ?1 AND t.id = ?2",
            [note_id, task_id],
            |r| {
                let path: String = r.get(1)?;
                Ok(NoteText {
                    id: Some(note_id.to_string()),
                    title: r.get(0)?,
                    text: home.read_note(&path).unwrap_or_default(),
                    version: r.get(2)?,
                    scope: r.get(3)?,
                    writer: NoteWriter::of(&r.get::<_, String>(4)?),
                })
            },
        )
        .optional()
        .map_err(Into::into)
    }

    /// Where a note given with a task stands, by its id.
    pub fn given_note_stands(&self, id: &str) -> Result<GivenStands> {
        stands(&self.lock(), id)
    }

    /// Must a viewer whose vault is shut be kept from what carries these
    /// labels, for the note given with it? One that can't be looked up: yes.
    pub fn given_note_put_away(&self, labels: &[ContentLabel]) -> bool {
        labels.iter().filter(|l| l.kind == GIVEN_NOTE).any(|l| {
            let stands = l.id.as_deref().map(|id| self.given_note_stands(id));
            !matches!(stands, Some(Ok(GivenStands::Here)))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        flow_check, Actor, Channel, Clearance, CompartmentFilter, MemoryLevel, NewTask,
        ResolvedClearance, TaskNote,
    };
    use super::*;

    const WORDS: &str = "Two quotes, both from harbour firms.";

    fn store() -> (tempfile::TempDir, Home, Store, Actor) {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at(dir.path().join("home"));
        home.init().unwrap();
        let store = Store::open(&home.db_path()).unwrap();
        (dir, home, store, Actor::new("human:test"))
    }

    /// A task with a note: (the task, its note).
    fn task(store: &Store, home: &Home, me: &Actor) -> (String, String) {
        let made = store
            .add_task_text(
                me,
                home,
                &NewTask {
                    text: "Compare the quotes",
                    note: Some(WORDS),
                    ..Default::default()
                },
            )
            .unwrap();
        match made.note {
            TaskNote::Here(note) => (made.id, note.id.unwrap()),
            other => panic!("{other:?}"),
        }
    }

    fn cleared(memory: MemoryLevel, areas: &[String]) -> ResolvedClearance {
        ResolvedClearance {
            agent_id: "ag_hand".into(),
            filter: (memory == MemoryLevel::Compartments)
                .then(|| CompartmentFilter::areas_only(areas)),
            clearance: Clearance {
                memory,
                talk: vec!["ag_hand".into()],
                boards: vec!["Plans".into()],
                ..Default::default()
            },
        }
    }

    /// THE NOTE OF A TASK PASSES IN A BRIEF AT EVERY LEVEL, AND NOWHERE ELSE
    /// FOR BEING GIVEN: a read, a message and a board judge it as any note of
    /// its area. In the vault it passes nowhere.
    #[test]
    fn test_a_given_note_passes_in_a_brief_alone() {
        let levels = [
            (cleared(MemoryLevel::None, &[]), false, false),
            (
                cleared(MemoryLevel::Compartments, &["work".into()]),
                true,
                false,
            ),
            (cleared(MemoryLevel::All, &[]), true, true),
        ];
        for (to, work, health) in &levels {
            for (area, as_a_note) in [("work", work), ("health", health)] {
                let given = [ContentLabel::given_note("nt_1", area, NoteWriter::Owner)];
                flow_check(&given, to, Channel::Brief).unwrap();
                for via in [
                    Channel::Read,
                    Channel::Message { sender: to },
                    Channel::Board { board: "Plans" },
                ] {
                    assert_eq!(flow_check(&given, to, via).is_ok(), *as_a_note, "{area}");
                }
            }
            let vaulted = [ContentLabel::given_note(
                "nt_1",
                "private",
                NoteWriter::Owner,
            )];
            for via in [
                Channel::Brief,
                Channel::Read,
                Channel::Message { sender: to },
                Channel::Board { board: "Plans" },
            ] {
                assert!(flow_check(&vaulted, to, via).is_err());
            }
        }
    }

    /// Read again, its label says where the note is NOW; one in the vault,
    /// deleted, not held here or named by nothing is private.
    #[test]
    fn test_its_label_is_read_again_from_the_note() {
        let (_dir, home, store, me) = store();
        let (_, note) = task(&store, &home, &me);
        let label = ContentLabel::given_note(&note, "personal", NoteWriter::Owner);
        assert_eq!(label.describe(), "the task's note (personal)");
        let now = |label: &ContentLabel| {
            let read = store
                .labels_read_again(std::slice::from_ref(label))
                .unwrap();
            assert_eq!(
                (read[0].kind.as_str(), read[0].outside),
                (GIVEN_NOTE, false)
            );
            read[0].area.clone().unwrap()
        };
        let put = |area: &str| {
            let version = store.note(&home, &note).unwrap().map_or(2, |n| n.0.version);
            store
                .update_note(&me, &home, &note, None, None, None, Some(area), version)
                .unwrap();
        };
        assert_eq!(now(&label), "personal");
        put("work");
        assert_eq!(now(&label), "work");
        store
            .set_note_status(&me, &home, &note, "archived")
            .unwrap();
        assert_eq!(now(&label), "work", "put aside is not gone");
        put("private");
        assert_eq!(now(&label), "private");
        assert_eq!(store.given_note_stands(&note).unwrap(), GivenStands::Vault);

        let (_, gone) = task(&store, &home, &me);
        let mut label = ContentLabel::given_note(&gone, "personal", NoteWriter::Owner);
        store.set_note_status(&me, &home, &gone, "deleted").unwrap();
        assert_eq!(
            store.given_note_stands(&gone).unwrap(),
            GivenStands::Deleted
        );
        assert_eq!(now(&label), "private");
        label.id = Some("nt_elsewhere".into());
        assert_eq!(now(&label), "private");
        label.id = None;
        assert_eq!(now(&label), "private");
    }

    /// Its words are read for the task that names it and for no other, and
    /// never out of the vault, open or not.
    #[test]
    fn test_only_the_note_of_the_task_is_read_to_give() {
        let (_dir, home, store, me) = store();
        let (mine, note) = task(&store, &home, &me);
        let (other, _) = task(&store, &home, &me);
        let read = |task: &str| store.note_to_give(&home, task, &note).unwrap();
        let got = read(&mine).unwrap();
        assert_eq!((got.text.as_str(), got.version), (WORDS, 1));
        assert_eq!(
            (got.scope.as_str(), got.writer),
            ("personal", NoteWriter::Owner)
        );
        assert!(read(&other).is_none(), "another task's");
        store
            .update_note(&me, &home, &note, None, None, None, Some("private"), 1)
            .unwrap();
        assert!(read(&mine).is_none());
        store.vault_unlock(5);
        assert!(read(&mine).is_none(), "nor with the vault open");
    }

    /// AN APPROVAL'S CARD HOLDS THE BRIEF BACK once the note in it is in the
    /// vault, until the vault is open. Every way to read one does.
    #[test]
    fn test_a_card_closes_with_the_vault_once_its_note_is_put_away() {
        let (_dir, home, store, me) = store();
        let (_, note) = task(&store, &home, &me);
        let job = store
            .create_agent_task_labelled(
                &me,
                None,
                Some("ag_hand"),
                "Compare the quotes",
                WORDS,
                &["read".into()],
                None,
                false,
                &[],
                None,
                &[
                    ContentLabel::owner_words("Compare the quotes"),
                    ContentLabel::given_note(&note, "personal", NoteWriter::Owner),
                ],
            )
            .unwrap()
            .id;
        let id = store
            .add_approval(&job, "dispatch", None, "Start", &json!({}), "pending", None)
            .unwrap();
        let cards = || {
            let open = store.private_visible();
            vec![
                store.approval(&id).unwrap().unwrap(),
                store.task_approvals(&job).unwrap().remove(0),
                store.pending_approvals(open).unwrap().remove(0),
                store.pending_approvals_by_agent(open, 5).unwrap()["ag_hand"].0[0].clone(),
            ]
        };
        for card in cards() {
            assert_eq!(
                (&card["brief"], &card["brief_closed"]),
                (&json!(WORDS), &json!(false))
            );
        }
        store
            .update_note(&me, &home, &note, None, None, None, Some("private"), 1)
            .unwrap();
        for card in cards() {
            assert_eq!(
                (&card["brief"], &card["brief_closed"]),
                (&Value::Null, &json!(true))
            );
            assert_eq!(card["request"], "Compare the quotes", "the rest stays");
        }
        store.vault_unlock(5);
        for card in cards() {
            assert_eq!(
                (&card["brief"], &card["brief_closed"]),
                (&json!(WORDS), &json!(false))
            );
        }
        store.vault_lock();
        store.set_note_status(&me, &home, &note, "deleted").unwrap();
        assert!(cards().iter().all(|c| c["brief"].is_null()), "nor one gone");
    }
}
