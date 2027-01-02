//! A TASK'S WORDS, FOR WHOEVER ASKS: its line, and the note that holds what is
//! longer (core `task_note.rs`, which writes both). `/v1/tasks` and the MCP
//! `tasks` tool say here what a caller may see and change:
//! - a note is given only to one that may read notes, and this one: not in the
//!   vault, inside its areas. Anyone but the owner sees NOTHING of another:
//!   not its id, its title, nor that it is there;
//! - words of a task from before, beyond its line, are the task's own: who may
//!   read the task has them already;
//! - a key that may not write notes never changes one by way of its task:
//!   words too long for the line then stay below it in the task itself.

use std::collections::HashMap;

use hearthloom_core::store::{
    capture_read_scope, Actor, NoteConflict, NoteMark, NoteOutOfReach, NoteWriter, ReadScopeGuard,
    TaskEdit, TaskNote, TaskRow, TaskText,
};
use serde_json::{json, Value};

use crate::agents::clearance::KeyAccess;
use crate::http::{is_owner_claims, ApiError, AuthInfo};
use crate::AppState;
use axum::http::StatusCode;

/// What a caller may do with tasks and with notes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TaskReach {
    pub owner: bool,
    pub reads_tasks: bool,
    pub writes_tasks: bool,
    pub reads_notes: bool,
    pub writes_notes: bool,
}

/// What `TaskReach::edit` and `attach` refuse, as HTTP says it.
fn refused(status: StatusCode, why: &str) -> ApiError {
    ApiError(status, why.into())
}

impl TaskReach {
    pub fn of(auth: &AuthInfo, access: Option<&KeyAccess>) -> Self {
        let all = TaskReach {
            owner: true,
            reads_tasks: true,
            writes_tasks: true,
            reads_notes: true,
            writes_notes: true,
        };
        let Some(claims) = &auth.0 else { return all };
        if let Some(grants) = &claims.grants {
            // a kind the owner turned off for an agent is off here too
            let off = access
                .filter(|a| a.agent.is_some())
                .is_some_and(|a| a.live.sees.decided("notes") && !a.live.sees.on("notes"));
            return TaskReach {
                owner: false,
                reads_tasks: grants.tasks.can_read(),
                writes_tasks: grants.tasks.can_write(),
                reads_notes: grants.notes.can_read() && !off,
                writes_notes: grants.notes.can_write(),
            };
        }
        if is_owner_claims(claims, false) {
            return all;
        }
        let has = |scope: &str| claims.scopes.iter().any(|s| s == scope);
        TaskReach {
            owner: false,
            reads_tasks: has("read"),
            writes_tasks: has("write"),
            reads_notes: has("read"),
            writes_notes: has("write"),
        }
    }

    /// Reads on this thread, with notes or with every one out of reach.
    fn scope(notes: bool) -> ReadScopeGuard {
        let scope = capture_read_scope();
        match notes {
            true => scope.enter(),
            false => scope.without_notes().enter(),
        }
    }

    /// A task's words as this caller may read them.
    pub fn words(&self, state: &AppState, task: &TaskRow) -> anyhow::Result<TaskText> {
        let _scope = Self::scope(self.reads_notes);
        state.store.task_text(&state.home, task)
    }

    /// A task's note, for an answer.
    pub fn note(&self, note: &TaskNote) -> Value {
        match note {
            TaskNote::None => Value::Null,
            TaskNote::Here(n) => json!({
                "state": "here", "id": n.id, "text": n.text, "version": n.version,
                "writer": match n.writer {
                    NoteWriter::Owner => "owner",
                    NoteWriter::Agent => "agent",
                    NoteWriter::Imported => "imported",
                },
            }),
            TaskNote::Hidden | TaskNote::Missing if !self.owner => Value::Null,
            TaskNote::Hidden => json!({"state": "vault"}),
            TaskNote::Missing => json!({"state": "missing"}),
        }
    }

    /// A task's row, which names its note to the owner alone.
    pub fn row(&self, task: &TaskRow) -> Value {
        let mut row = json!(task);
        if let Some(row) = row.as_object_mut().filter(|_| !self.owner) {
            row.remove("linked_note");
        }
        row
    }

    /// Whether each of these tasks has a note, as a list says it: null for one
    /// that has none or that this caller may not know of.
    pub fn marks(
        &self,
        state: &AppState,
        tasks: &[TaskRow],
    ) -> anyhow::Result<HashMap<String, Value>> {
        let _scope = Self::scope(self.reads_notes);
        let marks = state.store.task_note_marks(tasks)?;
        let say = |task: &TaskRow| match marks.get(&task.id) {
            Some(NoteMark::Here(id)) => json!({"state": "here", "id": id}),
            Some(NoteMark::Hidden) if self.owner => json!({"state": "vault"}),
            Some(NoteMark::Missing) if self.owner => json!({"state": "missing"}),
            _ => Value::Null,
        };
        Ok(tasks.iter().map(|t| (t.id.clone(), say(t))).collect())
    }

    /// The rows of a list, each with its line and whether it has a note.
    pub fn rows(&self, state: &AppState, tasks: &[TaskRow]) -> anyhow::Result<Vec<Value>> {
        let mut marks = self.marks(state, tasks)?;
        let row = |task: &TaskRow| {
            let mut row = self.row(task);
            row["line"] = json!(hearthloom_core::store::task_line(&task.description));
            row["note"] = marks.remove(&task.id).unwrap_or_default();
            row
        };
        Ok(tasks.iter().map(row).collect())
    }

    /// What a write answers: the task as it stands now. `line`: the caller sent
    /// its words. One that may not read tasks is told no more than it sent.
    pub fn written(&self, state: &AppState, now: TaskText, line: bool) -> anyhow::Result<Value> {
        let mut out = json!({"id": now.id, "line": null, "rest": null, "note": null,
                             "split": now.split});
        if !self.reads_tasks {
            if line {
                out["line"] = json!(now.line);
            }
            return Ok(out);
        }
        let now = match state.store.task(&now.id)? {
            Some(task) => self.words(state, &task)?,
            None => now,
        };
        out["line"] = json!(now.line);
        out["rest"] = json!(now.rest);
        out["note"] = self.note(&now.note);
        Ok(out)
    }

    /// Change a task and its note. Nothing is changed when it is refused.
    pub fn edit(
        &self,
        state: &AppState,
        actor: &Actor,
        id: &str,
        edit: &TaskEdit,
    ) -> Result<TaskText, ApiError> {
        if edit.note.is_some() && !self.writes_notes {
            // said before looking, or it would tell whether there is one
            return Err(refused(
                StatusCode::FORBIDDEN,
                "this key can't change a task's note: it has no grant to write notes",
            ));
        }
        let done = {
            let _scope = Self::scope(self.writes_notes);
            state.store.edit_task_text(actor, &state.home, id, edit)
        };
        done.map_err(|err| self.refusal(state, id, err))
    }

    /// Attach a note that exists. For the owner.
    pub fn attach(
        &self,
        state: &AppState,
        actor: &Actor,
        id: &str,
        note: &str,
    ) -> Result<(), ApiError> {
        let found = state.store.note_uncounted(&state.home, note)?;
        if !found.is_some_and(|(n, _)| n.kind == "note" && n.status != "deleted") {
            return Err(refused(StatusCode::NOT_FOUND, "no such note"));
        }
        (state.store.set_task_note(actor, id, Some(note)))
            .map_err(|err| self.refusal(state, id, err))
    }

    fn refusal(&self, state: &AppState, id: &str, err: anyhow::Error) -> ApiError {
        let conflict = |why: &str| refused(StatusCode::CONFLICT, why);
        if err.downcast_ref::<NoteConflict>().is_some() {
            return conflict("Its note was changed since you opened it.");
        }
        if err.downcast_ref::<NoteOutOfReach>().is_none() {
            return err.into();
        }
        if !self.owner {
            return conflict("This key can't change this task's note.");
        }
        let task = state.store.task(id).ok().flatten();
        let words = task.and_then(|t| state.store.task_text(&state.home, &t).ok());
        match words.map(|w| w.note) {
            Some(TaskNote::Missing) => conflict("Its note isn't on this computer yet."),
            _ => conflict("Its note is in your vault. Unlock the vault to change it."),
        }
    }
}

#[cfg(test)]
#[path = "task_words_tests.rs"]
mod tests;
