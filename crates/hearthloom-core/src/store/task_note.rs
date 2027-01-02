//! A TASK IS ONE SHORT LINE, AND MAY HAVE A NOTE.
//!
//! The line is `tasks.description`; the note is an ordinary note, named by
//! the task's `linked_note`. Whatever makes a task or changes its words goes
//! through here, so one rule says what is the line and what goes in the
//! note, and no word is lost between the two:
//! - `split_task`, THE one splitter, on the text as it was typed;
//! - `add_task_text` and `edit_task_text`, which write the note before the
//!   row that leaves its words out;
//! - `task_text`, a task as this reader may see it, and `task_note_marks`.
//!
//! A ROW FROM BEFORE, longer than a line, is never rewritten for this. Its
//! first sentence is shown as the line and its other words as its note, one
//! with no id and version 0; the first change of either makes them a real one.

use std::collections::{HashMap, HashSet};
use std::fmt;

use anyhow::{anyhow, Result};
use rusqlite::OptionalExtension;
use serde_json::{json, Value};

use super::notes::{NoteConflict, NoteWriter, AGENT_ORIGIN, NATIVE_ORIGIN};
use super::repair::stamp_after;
use super::tasks::{extract_hashtags, is_hashtag, TaskRow};
use super::{record_mutation, Actor, Store};
use crate::ids;
use crate::ingest::one_line;
use crate::paths::Home;

/// The longest a task's line is: two rows on the Desk.
pub const TASK_LINE_CHARS: usize = 120;

/// The ids of reminders that come from a phone, which writes their text again
/// at every sync.
const REMINDER: &str = "tk_rem_";

/// What a text becomes as a task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Split {
    pub line: String,
    /// What goes in the note; None when the line says it all.
    pub rest: Option<String>,
}

fn is_break(c: char) -> bool {
    matches!(
        c,
        '\r' | '\n' | '\u{0b}' | '\u{0c}' | '\u{85}' | '\u{2028}' | '\u{2029}'
    )
}

fn size(text: &str) -> usize {
    text.chars().count()
}

/// THE ONE SPLITTER: the line of a task, and what goes in its note.
///
/// A text that is one line and short enough is the line. Otherwise the line is
/// its first line, its first sentence, or its first clause, whichever comes
/// first that fits and says something, and the note is what follows. When
/// there is none the line is its beginning, cut at a word, and the note is the
/// WHOLE text. #tags at the very end stay with the line; any others in the
/// note mean nothing.
pub fn split_task(raw: &str) -> Split {
    let text = raw.trim();
    let (body, tags) = tags_at_the_end(text);
    if is_a_line(body) {
        return Split {
            line: text.to_string(),
            rest: None,
        };
    }
    let mut split = split_stored(body);
    for tag in tags {
        split.line.push(' ');
        split.line.push_str(tag);
    }
    split
}

fn is_a_line(text: &str) -> bool {
    !text.contains(is_break) && size(text) <= TASK_LINE_CHARS
}

/// `split_task` for words as a row holds them: the #tags were read when they
/// were typed, so one still there is a word like any other.
fn split_stored(text: &str) -> Split {
    let body = text.trim();
    if is_a_line(body) {
        return Split {
            line: body.to_string(),
            rest: None,
        };
    }
    let split = |line: &str, rest: &str| {
        let rest = rest.trim_end();
        Split {
            line: tidy(line),
            rest: (!rest.trim().is_empty()).then(|| rest.to_string()),
        }
    };
    let cut = |from: &str| split(&cut_at_word(from), body);

    let (first, after) = match body.find(is_break) {
        Some(at) => (body[..at].trim_end(), below(&body[at..])),
        None => (body, ""),
    };
    if let Some(item) = list_item(first) {
        // a list with no heading: its first item names it
        return cut(item);
    }
    let first = heading(first);
    if !after.is_empty() {
        if !says_something(first) {
            return cut(body);
        }
        if size(first) <= TASK_LINE_CHARS {
            return split(first, after);
        }
    }
    let joined = |here: &str| match (here.trim(), after) {
        ("", after) => after.to_string(),
        (here, "") => here.to_string(),
        (here, after) => format!("{here}\n{after}"),
    };
    let fits = |text: &str| says_something(text) && size(text) <= TASK_LINE_CHARS;
    for end in sentence_ends(first) {
        if fits(first[..end].trim()) {
            return split(&first[..end], &joined(&first[end..]));
        }
    }
    for (end, next) in clause_ends(first) {
        if fits(first[..end].trim()) {
            return split(&first[..end], &joined(&first[next..]));
        }
    }
    cut(first)
}

/// The line to show for a task's stored text, one from before this rule too.
pub fn task_line(description: &str) -> String {
    split_stored(description).line
}

/// Work somebody else wrote down, as a task: with what "done" means behind the
/// line where both fit, else at the end of the note.
pub fn split_work(text: &str, note: Option<&str>, when: &str) -> Split {
    let Split { mut line, rest } = split_task(text);
    let mut rest = joined(&[rest.as_deref(), note]);
    let when = when.trim();
    if !when.is_empty() {
        let both = format!("{line} (done when: {when})");
        if rest.is_none() && !when.contains(is_break) && size(&both) <= TASK_LINE_CHARS {
            line = both;
        } else {
            rest = joined(&[rest.as_deref(), Some(&format!("Done when: {when}"))]);
        }
    }
    Split { line, rest }
}

/// The #tags a text ends with, and the text before them. A text of tags alone
/// keeps them.
fn tags_at_the_end(text: &str) -> (&str, Vec<&str>) {
    let mut body = text;
    let mut tags = Vec::new();
    while let Some(word) = body
        .split_whitespace()
        .next_back()
        .filter(|w| is_hashtag(w))
    {
        body = body[..body.len() - word.len()].trim_end();
        tags.push(word);
    }
    if body.is_empty() {
        return (text, Vec::new());
    }
    tags.reverse();
    (body, tags)
}

/// What stands below a line: no blank lines before it, its own spaces kept.
fn below(text: &str) -> &str {
    let mut rest = text;
    loop {
        let trimmed = rest.trim_start_matches(is_break);
        match trimmed.find(is_break) {
            Some(at) if trimmed[..at].trim().is_empty() => rest = &trimmed[at..],
            _ if trimmed.trim().is_empty() => return "",
            _ => return trimmed,
        }
    }
}

/// The text of a list's item (`- milk`, `2. eggs`), or None.
fn list_item(line: &str) -> Option<&str> {
    let line = line.trim_start();
    let item = line.strip_prefix(['-', '*', '+', '•']).or_else(|| {
        let digits = line.trim_start_matches(|c: char| c.is_ascii_digit());
        (digits.len() < line.len() && line.len() - digits.len() <= 3)
            .then(|| digits.strip_prefix(['.', ')']))
            .flatten()
    })?;
    item.starts_with(char::is_whitespace).then(|| item.trim())
}

/// A heading's words: `## Plan` and `**Plan**` are `Plan`.
fn heading(line: &str) -> &str {
    let bare = line.trim_start_matches('#');
    let line = if bare.len() < line.len() && bare.starts_with(char::is_whitespace) {
        bare.trim()
    } else {
        line.trim()
    };
    line.strip_prefix("**")
        .and_then(|l| l.strip_suffix("**"))
        .filter(|l| !l.is_empty() && !l.contains("**"))
        .unwrap_or(line)
}

/// Is this enough to know what the task is? "Hi," and "To do:" are not.
fn says_something(text: &str) -> bool {
    const OPENERS: &[&str] = &["hi", "hello", "hey", "dear", "ok", "okay", "thanks"];
    let mut words = text
        .split_whitespace()
        .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()))
        .filter(|w| !w.is_empty())
        .peekable();
    if words
        .peek()
        .is_some_and(|w| OPENERS.contains(&w.to_lowercase().as_str()))
    {
        return false;
    }
    let (mut count, mut weight) = (0, 0);
    for word in words {
        count += 1;
        // a character of Chinese or Japanese says about what a word's part does
        weight += word
            .chars()
            .map(|c| if c >= '\u{2e80}' { 3 } else { 1 })
            .sum::<usize>();
    }
    weight >= 12 || (count >= 2 && weight >= 7)
}

/// A word whose full stop ends no sentence.
fn is_short_form(word: &str) -> bool {
    const SHORT: &[&str] = &[
        "mr", "mrs", "ms", "dr", "prof", "st", "sr", "jr", "vs", "no", "nr", "inc", "ltd", "co",
        "corp", "gen", "sen", "rep", "rev", "capt", "sgt", "lt", "col", "dept", "est", "fig",
        "vol", "ed", "approx", "ca", "incl", "etc", "jan", "feb", "mar", "apr", "jun", "jul",
        "aug", "sep", "sept", "oct", "nov", "dec", "mon", "tue", "wed", "thu", "fri", "sat", "sun",
    ];
    let mut letters = word.chars();
    (letters.next().is_some_and(char::is_alphabetic) && letters.next().is_none())
        || SHORT.contains(&word.to_lowercase().as_str())
}

/// The last word of a text, without the marks around it.
fn last_word(text: &str) -> &str {
    text.trim_end_matches(|c: char| !c.is_alphanumeric())
        .rsplit(|c: char| !c.is_alphanumeric())
        .next()
        .unwrap_or("")
}

/// How many brackets are still open, one character further on.
fn brackets(open: usize, c: char) -> usize {
    match c {
        '(' | '[' => open + 1,
        ')' | ']' => open.saturating_sub(1),
        _ => open,
    }
}

/// Where each sentence of a line ends, its closing quote or bracket with it.
/// Looked for as far as a task's line can go: a text can be very long.
fn sentence_ends(text: &str) -> Vec<usize> {
    const CLOSING: &[char] = &[
        '.', '!', '?', '…', '。', '！', '？', '"', '\'', '”', '’', ')', ']', '»', '」', '』', '）',
    ];
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut ends = Vec::new();
    let (mut i, mut open) = (0, 0);
    while i < chars.len().min(TASK_LINE_CHARS) {
        let (at, c) = chars[i];
        open = brackets(open, c);
        let wide = matches!(c, '。' | '！' | '？');
        if !wide && !matches!(c, '.' | '!' | '?' | '…') {
            i += 1;
            continue;
        }
        let mut j = i + 1;
        while let Some((_, c)) = chars.get(j).filter(|(_, c)| CLOSING.contains(c)) {
            open = brackets(open, *c);
            j += 1;
        }
        let spaced = chars.get(j).is_none_or(|(_, c)| c.is_whitespace());
        let next = chars[j..].iter().find(|(_, c)| !c.is_whitespace());
        let begins = next.is_none_or(|(_, c)| !c.is_lowercase());
        let short_form = c == '.' && j == i + 1 && is_short_form(last_word(&text[..at]));
        let end = chars.get(j).map_or(text.len(), |(at, _)| *at);
        if (wide || (spaced && begins && !short_form)) && open == 0 {
            ends.push(end);
        }
        i = j;
    }
    ends
}

/// Where a clause ends, and where the one after it begins: at a colon, a
/// semicolon or a dash with space around it. As far as `sentence_ends` looks.
fn clause_ends(text: &str) -> Vec<(usize, usize)> {
    let mut ends = Vec::new();
    let mut open = 0;
    for (n, (at, c)) in text.char_indices().enumerate() {
        let after = at + c.len_utf8();
        let may = match c {
            ':' | ';' => true,
            '-' | '–' | '—' => text[..at].ends_with(char::is_whitespace),
            _ => false,
        };
        if may && open == 0 && text[after..].starts_with(char::is_whitespace) {
            ends.push((at, after));
        }
        open = brackets(open, c);
        if n >= TASK_LINE_CHARS && !c.is_whitespace() {
            break;
        }
    }
    ends
}

/// The beginning of a text in one line, cut at a word, with "…". Never in the
/// middle of an `@[Name]`.
fn cut_at_word(text: &str) -> String {
    let text = one_line(text);
    if size(&text) <= TASK_LINE_CHARS {
        return text;
    }
    let most = text
        .char_indices()
        .nth(TASK_LINE_CHARS - 1)
        .map_or(text.len(), |(at, _)| at);
    let mut cut = &text[..most];
    if let Some(space) = cut.rfind(char::is_whitespace).filter(|at| *at > most / 2) {
        cut = &cut[..space];
    }
    if let Some(open) = cut
        .rfind("@[")
        .filter(|at| *at > 0 && !cut[*at..].contains(']'))
    {
        cut = &cut[..open];
    }
    let cut = cut.trim_end_matches(|c: char| {
        c.is_whitespace() || matches!(c, ',' | ';' | ':' | '.' | '-' | '–' | '—' | '(' | '[')
    });
    format!("{cut}…")
}

/// A line taken out of a longer text: in one line, without the full stop,
/// colon or comma it ended with.
fn tidy(line: &str) -> String {
    let line = one_line(line);
    let bare = line.trim_end_matches([':', ',', ';']).trim_end();
    match bare.strip_suffix('.') {
        Some(stopped) if !stopped.ends_with('.') && !is_short_form(last_word(stopped)) => {
            stopped.to_string()
        }
        _ => bare.to_string(),
    }
}

/// A task's note, as the reader may see it.
#[derive(Debug, Clone, PartialEq)]
pub enum TaskNote {
    /// It has none, or the one it had was deleted.
    None,
    Here(NoteText),
    /// It has one, which this reader may not see: in the vault, or outside what
    /// a key may read. Only the owner is told even this much.
    Hidden,
    /// It has one that this node doesn't hold, or not yet.
    Missing,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NoteText {
    /// None, with version 0: the words of a task from before, beyond its line.
    pub id: Option<String>,
    pub title: String,
    pub text: String,
    pub version: i64,
    pub scope: String,
    pub writer: NoteWriter,
}

/// That there is more to a task than its line, for a list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoteMark {
    /// Its note's id; None for words the row still holds itself.
    Here(Option<String>),
    Hidden,
    Missing,
}

/// A task to make, in the words it was asked in.
#[derive(Debug, Clone)]
pub struct NewTask<'a> {
    pub kind: &'a str,
    /// Split when it is more than a line.
    pub text: &'a str,
    /// What goes in its note beside what `text` was too long for.
    pub note: Option<&'a str>,
    pub payload: Option<&'a Value>,
    pub template_id: Option<&'a str>,
    pub frequency: &'a str,
    pub scope: &'a str,
    pub goal_id: Option<&'a str>,
    pub remind_at: Option<&'a str>,
    /// Beside the #tags its line has.
    pub tags: &'a [String],
    /// Who wrote the words, as a note's origin says it. An agent's actor is
    /// filed as an agent's whatever stands here.
    pub origin: &'a str,
}

impl Default for NewTask<'_> {
    fn default() -> Self {
        NewTask {
            kind: "plain",
            text: "",
            note: None,
            payload: None,
            template_id: None,
            frequency: "one-time",
            scope: "personal",
            goal_id: None,
            remind_at: None,
            tags: &[],
            origin: NATIVE_ORIGIN,
        }
    }
}

/// A change to a task: what is None stays as it is.
#[derive(Debug, Clone, Default)]
pub struct TaskEdit<'a> {
    pub text: Option<&'a str>,
    pub note: Option<NoteEdit<'a>>,
    pub payload: Option<&'a Value>,
    pub status: Option<&'a str>,
    pub remind_at: Option<Option<&'a str>>,
    pub goal_id: Option<Option<&'a str>>,
}

/// A change to a task's note. `text`: None or blank takes it off. `version`:
/// the one that was read, None when there was none. `id`: the note that was
/// read, since its number may be another note's by now; Some(None) for words the
/// row holds itself or when there was none, None from a caller that doesn't say.
#[derive(Debug, Clone, Copy)]
pub struct NoteEdit<'a> {
    pub text: Option<&'a str>,
    pub version: Option<i64>,
    pub id: Option<Option<&'a str>>,
}

/// A task as this reader may see it.
#[derive(Debug, Clone)]
pub struct TaskText {
    pub id: String,
    pub line: String,
    /// Words of the row beyond its line that aren't its note: a reminder's,
    /// which its phone writes again at every sync, or those of a task from
    /// before that has a note of its own too.
    pub rest: Option<String>,
    pub note: TaskNote,
    /// Words of the text just given went into the note.
    pub split: bool,
}

/// A task's note is out of reach for the one who would change it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoteOutOfReach;

impl fmt::Display for NoteOutOfReach {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "this task's note can't be changed from here: it is in the vault, or not on this \
             computer yet"
        )
    }
}

impl std::error::Error for NoteOutOfReach {}

/// Texts as one, a blank line between.
fn joined(texts: &[Option<&str>]) -> Option<String> {
    let said: Vec<&str> = texts
        .iter()
        .flatten()
        .filter(|t| !t.trim().is_empty())
        .map(|t| t.trim_end())
        .collect();
    (!said.is_empty()).then(|| said.join("\n\n"))
}

/// Does this text say that one again, a few of its words changed or not? It does
/// when it has two thirds of its pairs of words, whatever the space between them.
fn says_again(text: &str, that: &str) -> bool {
    let words: Vec<&str> = text.split_whitespace().collect();
    let that: Vec<&str> = that.split_whitespace().collect();
    if that.len() < 2 {
        return that.iter().all(|word| words.contains(word));
    }
    let said: HashSet<(&str, &str)> = words.windows(2).map(|w| (w[0], w[1])).collect();
    let pairs = that.windows(2).map(|w| (w[0], w[1]));
    let again = pairs.filter(|pair| said.contains(pair)).count();
    again * 3 >= (that.len() - 1) * 2
}

/// What a task's note is called: its line, without the tags.
fn note_title(line: &str) -> String {
    let (clean, _) = extract_hashtags(line);
    if clean.is_empty() {
        line.trim().to_string()
    } else {
        clean
    }
}

impl Store {
    /// Make a task, and its note when the words are more than a line.
    pub fn add_task_text(&self, actor: &Actor, home: &Home, new: &NewTask) -> Result<TaskText> {
        let split = split_task(new.text);
        if split.line.is_empty() {
            return Err(anyhow!("task description is required"));
        }
        let text = joined(&[split.rest.as_deref(), new.note]);
        let made = self.note_then_task(
            actor,
            home,
            &split.line,
            text.as_deref(),
            new.scope,
            new.origin,
            |id, note| {
                self.insert_task(
                    id,
                    actor,
                    new.kind,
                    &split.line,
                    new.payload,
                    new.template_id,
                    new.frequency,
                    new.scope,
                    new.goal_id,
                    new.remind_at,
                    new.tags,
                    note,
                )
                .map(|()| true)
            },
        )?;
        let id = made.ok_or_else(|| anyhow!("the task wasn't made"))?;
        if self.task(&id)?.is_none() {
            // one made in the vault, by someone who can't see in there
            return Ok(TaskText {
                id,
                line: note_title(&split.line),
                rest: None,
                note: text.map_or(TaskNote::None, |_| TaskNote::Hidden),
                split: split.rest.is_some(),
            });
        }
        self.task_text_now(home, &id, split.rest.is_some())
    }

    /// The note of a task, then the task: words the row leaves out are never
    /// nowhere. `make` gets the task's id and its note's, and says whether it
    /// made one; when it didn't, the note goes again. The task's id, if made.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn note_then_task(
        &self,
        actor: &Actor,
        home: &Home,
        line: &str,
        text: Option<&str>,
        scope: &str,
        origin: &str,
        make: impl FnOnce(&str, Option<&str>) -> Result<bool>,
    ) -> Result<Option<String>> {
        let id = ids::task_id();
        let note = text
            .map(|text| {
                self.insert_task_note(actor, home, &id, &note_title(line), text, scope, origin)
            })
            .transpose()?;
        let made = make(&id, note.as_deref());
        if !matches!(made, Ok(true)) {
            if let Some(note) = &note {
                self.set_note_status(actor, home, note, "deleted")?;
            }
        }
        Ok(made?.then_some(id))
    }

    /// What a change to a task is refused for, whatever its note says: the task
    /// it is to change.
    pub fn check_task_edit(&self, id: &str, edit: &TaskEdit) -> Result<TaskRow> {
        let task = self
            .task(id)?
            .ok_or_else(|| anyhow!("no such task (or nothing to change): {id}"))?;
        if let Some(status) = edit.status {
            super::tasks::check_status(status)?;
            let alone = edit.text.is_none()
                && edit.payload.is_none()
                && edit.remind_at.is_none()
                && edit.goal_id.is_none();
            if task.status == "done" && alone {
                return Err(anyhow!("a finished task has to be reopened first: {id}"));
            }
        }
        Ok(task)
    }

    /// Change a task, its note with it. Nothing is lost on the way:
    /// - a text longer than a line puts its rest before what the note says;
    /// - what a row from before says beyond its line becomes its note;
    /// - the note is written before the row, and words that can't go into a
    ///   note out of reach stay in the row.
    ///
    /// A note changed since it was read is a `NoteConflict`, one this actor
    /// can't reach a `NoteOutOfReach`, and then nothing is changed.
    pub fn edit_task_text(
        &self,
        actor: &Actor,
        home: &Home,
        id: &str,
        edit: &TaskEdit,
    ) -> Result<TaskText> {
        // before the note is written
        let task = self.check_task_edit(id, edit)?;
        let now = self.task_text(home, &task)?;
        let typed = edit
            .text
            .map(str::trim)
            .filter(|t| !t.is_empty() && *t != task.description)
            .map(split_task);
        let more = typed.as_ref().and_then(|t| t.rest.as_deref());
        // a whole new text can say again what the row said: that is kept once
        let again = |said: &str| more.is_some_and(|more| says_again(more, said));
        // the row's own words beside its note, when the row is written again
        let beside = now
            .rest
            .as_deref()
            .filter(|said| typed.is_some() && !id.starts_with(REMINDER) && !again(said));
        let out_of_reach = matches!(now.note, TaskNote::Hidden | TaskNote::Missing);
        // the words a row from before shows as its note
        let own = match &now.note {
            TaskNote::Here(note) if note.id.is_none() => Some(note.text.as_str()),
            _ => None,
        };
        // what the note is to say; None leaves it as it is
        let words: Option<Option<String>> = match (&edit.note, &now.note) {
            (Some(_), _) if out_of_reach => return Err(NoteOutOfReach.into()),
            (Some(new), held) => {
                let (id, held) = match held {
                    TaskNote::Here(note) => (note.id.as_deref(), Some(note.version)),
                    _ => (None, None),
                };
                if new.version != held || new.id.is_some_and(|read| read != id) {
                    return Err(NoteConflict {
                        held,
                        sent: new.version,
                    }
                    .into());
                }
                Some(joined(&[more, beside, new.text]))
            }
            (None, _) if out_of_reach => None,
            (None, _) if own.is_some() && typed.is_some() => {
                Some(joined(&[more, own.filter(|own| !again(own))]))
            }
            (None, TaskNote::Here(note)) if more.is_some() || beside.is_some() => {
                Some(joined(&[more, beside, Some(&note.text)]))
            }
            (None, TaskNote::None) => joined(&[more, beside]).map(Some),
            _ => None,
        };
        let moved = words.is_some();

        let line = typed.as_ref().map_or(&now.line, |t| &t.line);
        self.write_task_note(actor, home, &task, &now, line, words)?;
        let stays = joined(&[more, beside]).filter(|_| out_of_reach);
        let text = typed.as_ref().map(|t| match &stays {
            Some(words) => format!("{}\n{words}", t.line),
            None => t.line.clone(),
        });
        if text.is_none() && own.is_some() && moved {
            self.keep_only_line(actor, id, &now.line)?;
        }
        if text.is_some()
            || edit.payload.is_some()
            || edit.status.is_some()
            || edit.remind_at.is_some()
            || edit.goal_id.is_some()
        {
            self.update_task(
                actor,
                id,
                text.as_deref(),
                edit.payload,
                edit.status,
                edit.remind_at,
                edit.goal_id,
            )?;
        }
        self.task_text_now(home, id, more.is_some() && stays.is_none())
    }

    /// Write what a task's note says from now on (None: as it is), under the
    /// name its line gives it.
    fn write_task_note(
        &self,
        actor: &Actor,
        home: &Home,
        task: &TaskRow,
        now: &TaskText,
        line: &str,
        words: Option<Option<String>>,
    ) -> Result<()> {
        let title = note_title(line);
        // (the note's id, and itself), when it is a real one
        let held = match &now.note {
            TaskNote::Here(note) => note.id.as_deref().map(|id| (id, note)),
            _ => None,
        };
        // its name follows the line for as long as it is the line
        let renamed = held
            .filter(|(_, note)| note.title == note_title(&now.line) && note.title != title)
            .map(|_| title.as_str());
        match (held, words) {
            (None, None | Some(None)) => Ok(()),
            (None, Some(Some(text))) => {
                let origin = match &now.note {
                    TaskNote::Here(_) => self.row_words_origin(&task.id)?,
                    _ => NATIVE_ORIGIN,
                };
                let scope = &task.scope;
                let note =
                    self.insert_task_note(actor, home, &task.id, &title, &text, scope, origin)?;
                let was = task.linked_note.as_deref();
                if self.link_task_note(actor, &task.id, was, Some(&note))? {
                    return Ok(());
                }
                self.set_note_status(actor, home, &note, "deleted")?;
                Err(NoteConflict {
                    held: None,
                    sent: None,
                }
                .into())
            }
            (Some((id, _)), Some(None)) => {
                self.link_task_note(actor, &task.id, Some(id), None)?;
                // one that was there by itself stays among the notes
                if self.made_for_a_task(id)? {
                    self.set_note_status(actor, home, id, "deleted")?;
                }
                Ok(())
            }
            (Some((id, note)), words) => {
                let text = words.flatten();
                if text.is_none() && renamed.is_none() {
                    return Ok(());
                }
                self.update_note(
                    actor,
                    home,
                    id,
                    renamed,
                    text.as_deref(),
                    None,
                    None,
                    note.version,
                )
                .map(|_| ())
            }
        }
    }

    /// A row from before becomes its line alone: its other words are in its
    /// note now. No #tag is read from it.
    fn keep_only_line(&self, actor: &Actor, id: &str, line: &str) -> Result<()> {
        let mut conn = self.lock();
        let conn = conn.transaction()?;
        let stamp: String =
            conn.query_row("SELECT updated_at FROM tasks WHERE id = ?1", [id], |r| {
                r.get(0)
            })?;
        let now = stamp_after(&stamp);
        conn.execute(
            "UPDATE tasks SET description = ?1, updated_at = ?2 WHERE id = ?3",
            [line, now.as_str(), id],
        )?;
        super::tasks::index_task_mentions(&conn, id, line)?;
        record_mutation(
            &conn,
            actor,
            "task_updated",
            &format!("task_updated:{id}:{now}:line"),
            &json!({"id": id}),
        )?;
        super::journal_row(&conn, actor, "task", "tasks", id, "update")?;
        conn.commit()?;
        Ok(())
    }

    /// A task as this reader may see it: its line, its note, and what it says
    /// beside them. It counts as no look at the note.
    pub fn task_text(&self, home: &Home, task: &TaskRow) -> Result<TaskText> {
        let Split { line, mut rest } = split_stored(&task.description);
        let note = match (self.note_stands(task)?, task.linked_note.as_deref()) {
            (Some(true), Some(id)) => match self.note_uncounted(home, id)? {
                None => TaskNote::Hidden,
                Some((row, text)) => TaskNote::Here(NoteText {
                    id: Some(row.id),
                    title: row.title,
                    text,
                    version: row.version,
                    scope: row.scope,
                    writer: NoteWriter::of(&row.origin),
                }),
            },
            (Some(false), _) => TaskNote::Missing,
            _ if task.id.starts_with(REMINDER) => TaskNote::None,
            _ => match rest.take() {
                None => TaskNote::None,
                Some(text) => TaskNote::Here(NoteText {
                    id: None,
                    title: note_title(&line),
                    text,
                    version: 0,
                    scope: task.scope.clone(),
                    writer: NoteWriter::of(self.row_words_origin(&task.id)?),
                }),
            },
        };
        Ok(TaskText {
            id: task.id.clone(),
            line,
            rest,
            note,
            split: false,
        })
    }

    /// The task as it stands after a change. One the writer just put out of its
    /// own sight is still its answer's to name.
    fn task_text_now(&self, home: &Home, id: &str, split: bool) -> Result<TaskText> {
        let now = match self.task(id)? {
            Some(task) => self.task_text(home, &task)?,
            None => TaskText {
                id: id.into(),
                line: String::new(),
                rest: None,
                note: TaskNote::Hidden,
                split,
            },
        };
        Ok(TaskText { split, ..now })
    }

    /// The note a task names, if it still stands: is it here? None for a task
    /// that names none, or one that was deleted.
    pub(super) fn note_stands(&self, task: &TaskRow) -> Result<Option<bool>> {
        let Some(id) = task.linked_note.as_deref() else {
            return Ok(None);
        };
        let row: Option<(String, String)> = self
            .lock()
            .query_row(
                "SELECT status, kind FROM notes_index WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        Ok(match row {
            None => Some(false),
            Some((status, kind)) => (status != "deleted" && kind == "note").then_some(true),
        })
    }

    /// The title of a task's note, for the memory the task leaves: only of one
    /// in the same area, so that the memory tells nobody more than the task
    /// would, and never of one in the vault.
    pub(super) fn note_to_name(&self, task: &TaskRow) -> Result<Option<String>> {
        Ok(self
            .lock()
            .query_row(
                "SELECT title FROM notes_index WHERE id = ?1 AND kind = 'note'
                     AND status != 'deleted' AND scope = ?2 AND scope != 'private'",
                rusqlite::params![task.linked_note, task.scope],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Make the note of a task. Its file is named after the task too: two
    /// nodes that make a note of one title must never make one file.
    #[allow(clippy::too_many_arguments)]
    pub fn insert_task_note(
        &self,
        actor: &Actor,
        home: &Home,
        task_id: &str,
        title: &str,
        text: &str,
        scope: &str,
        origin: &str,
    ) -> Result<String> {
        let tail: String = task_id
            .chars()
            .rev()
            .filter(|c| c.is_ascii_alphanumeric())
            .take(8)
            .collect();
        let now = crate::time::now_utc();
        self.insert_note(
            actor,
            home,
            title,
            text,
            &[],
            scope,
            Some(task_id),
            origin,
            // dated, as an import without a date isn't
            Some((&now, &now)),
            "note",
            None,
            Some(&tail),
        )
    }

    /// Who wrote the words a row holds, as a note's origin says it: an agent,
    /// if this node saw one make or change the row. Else they count as the
    /// owner's, as a task's words do everywhere.
    fn row_words_origin(&self, id: &str) -> Result<&'static str> {
        let by_agent: bool = self.lock().query_row(
            "SELECT EXISTS (SELECT 1 FROM op_journal WHERE entity_kind = 'task'
                 AND entity_id = ?1 AND actor LIKE 'agent:%')",
            [id],
            |r| r.get(0),
        )?;
        Ok(if by_agent {
            AGENT_ORIGIN
        } else {
            NATIVE_ORIGIN
        })
    }

    /// Was this note made for a task (not attached to one later)? As its first
    /// entry in the journal says: the row names the task it is at now.
    fn made_for_a_task(&self, note: &str) -> Result<bool> {
        Ok(self.lock().query_row(
            "SELECT EXISTS (SELECT 1 FROM op_journal WHERE entity_kind = 'note'
                 AND entity_id = ?1 AND op = 'create'
                 AND json_extract(post_image, '$.linked_task') IS NOT NULL)",
            [note],
            |r| r.get(0),
        )?)
    }

    /// Attach a note that exists to a task, or take its note off (the note
    /// itself stays). Both must be within the caller's sight.
    pub fn set_task_note(&self, actor: &Actor, task_id: &str, note: Option<&str>) -> Result<()> {
        let task = self
            .task(task_id)?
            .ok_or_else(|| anyhow!("no such task: {task_id}"))?;
        if let Some(note) = note {
            let guard = self.note_guard("");
            let found: bool = self.lock().query_row(
                &format!(
                    "SELECT COUNT(*) > 0 FROM notes_index
                     WHERE id = ?1 AND kind = 'note' AND status != 'deleted'{guard}"
                ),
                [note],
                |r| r.get(0),
            )?;
            if !found {
                return Err(anyhow!("no such note: {note}"));
            }
        }
        if !self.link_task_note(actor, task_id, task.linked_note.as_deref(), note)? {
            return Err(NoteConflict {
                held: None,
                sent: None,
            }
            .into());
        }
        Ok(())
    }

    /// Make a note just written the task's, if the task has none that stands.
    /// It may be out of its writer's sight by now: a privacy rule can have put
    /// it in the vault.
    pub fn first_task_note(&self, actor: &Actor, task: &TaskRow, note: &str) -> Result<bool> {
        if self.note_stands(task)?.is_some() {
            return Ok(false);
        }
        self.link_task_note(actor, &task.id, task.linked_note.as_deref(), Some(note))
    }

    /// `set_task_note` without asking what the caller may see: for a note just
    /// made, or one that goes on with a task that repeats. `was`: the note the
    /// task named when it was read; false, and nothing done, when it names
    /// another by now.
    pub(super) fn link_task_note(
        &self,
        actor: &Actor,
        task_id: &str,
        was: Option<&str>,
        note: Option<&str>,
    ) -> Result<bool> {
        let mut conn = self.lock();
        let conn = conn.transaction()?;
        let (stamp, held): (String, Option<String>) = conn.query_row(
            "SELECT updated_at, linked_note FROM tasks WHERE id = ?1",
            [task_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if held.as_deref() != was {
            return Ok(false);
        }
        if was != note {
            // later than the row's own stamp, or a node that holds the old
            // link keeps it
            let now = stamp_after(&stamp);
            conn.execute(
                "UPDATE tasks SET linked_note = ?1, updated_at = ?2 WHERE id = ?3",
                rusqlite::params![note, now, task_id],
            )?;
            record_mutation(
                &conn,
                actor,
                "task_note_set",
                &format!("task_note_set:{task_id}:{now}"),
                &json!({"id": task_id, "note": note}),
            )?;
            super::journal_row(&conn, actor, "task", "tasks", task_id, "update")?;
        }
        // the note says which task it is of, too
        let other: Option<Option<String>> = conn
            .query_row(
                "SELECT updated_at FROM notes_index WHERE id = ?1 AND linked_task IS NOT ?2",
                rusqlite::params![note, task_id],
                |r| r.get(0),
            )
            .optional()?;
        if let (Some(note), Some(stamp)) = (note, other) {
            conn.execute(
                "UPDATE notes_index SET linked_task = ?1, updated_at = ?2 WHERE id = ?3",
                rusqlite::params![task_id, stamp_after(stamp.as_deref().unwrap_or("")), note],
            )?;
            super::journal_row(&conn, actor, "note", "notes_index", note, "update")?;
        }
        conn.commit()?;
        Ok(true)
    }

    /// Which of these tasks say more than their line, by the task's id.
    pub fn task_note_marks(&self, tasks: &[TaskRow]) -> Result<HashMap<String, NoteMark>> {
        let hider = self.scope_hider();
        let hidden = |scope: &str| super::notes_hidden() || hider(scope);
        let conn = self.lock();
        let mut read =
            conn.prepare_cached("SELECT scope, status, kind FROM notes_index WHERE id = ?1")?;
        let mut marks = HashMap::new();
        for task in tasks {
            let mut mark = None;
            if let Some(note) = task.linked_note.as_deref() {
                let row: Option<(String, String, String)> = read
                    .query_row([note], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                    .optional()?;
                mark = match row {
                    None => Some(NoteMark::Missing),
                    Some((_, status, kind)) if status == "deleted" || kind != "note" => None,
                    Some((scope, ..)) if hidden(&scope) => Some(NoteMark::Hidden),
                    Some(_) => Some(NoteMark::Here(Some(note.to_string()))),
                };
            }
            if mark.is_none() && !is_a_line(&task.description) {
                mark = Some(NoteMark::Here(None));
            }
            if let Some(mark) = mark {
                marks.insert(task.id.clone(), mark);
            }
        }
        Ok(marks)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn split(text: &str) -> (String, String) {
        let split = split_task(text);
        (split.line, split.rest.unwrap_or_default())
    }

    #[test]
    fn test_a_short_line_is_the_task_as_it_was_typed() {
        for text in [
            "Buy milk",
            "Call Jane. Then Tom.",
            "Renew the passport #today #errands",
            "Read https://example.com/a?b=c#d: it is short",
            "Ask about #7",
        ] {
            assert_eq!(split(text), (text.to_string(), String::new()));
        }
        assert_eq!(split("  Buy milk \n").0, "Buy milk");
    }

    #[test]
    fn test_a_first_line_is_the_task_and_the_rest_its_note() {
        assert_eq!(
            split("Plan the spring campaign\n\n  1. three posts\n  2. one letter\n"),
            (
                "Plan the spring campaign".into(),
                "  1. three posts\n  2. one letter".into()
            )
        );
        assert_eq!(
            split("## Plan the campaign:\r\nUse public pages."),
            ("Plan the campaign".into(), "Use public pages.".into())
        );
        assert_eq!(
            split("**Plan the campaign**\nUse public pages."),
            ("Plan the campaign".into(), "Use public pages.".into())
        );
        // tags at the very end are the task's; the ones inside are words
        assert_eq!(
            split("Plan the campaign\nMind the #launch tag.\n#urgent #work"),
            (
                "Plan the campaign #urgent #work".into(),
                "Mind the #launch tag.".into()
            )
        );
    }

    #[test]
    fn test_a_first_sentence_is_the_task_when_it_all_stands_in_one_line() {
        let more =
            "Use public web pages only: the project's own site and its repository. ".repeat(4);
        assert_eq!(
            split(&format!(
                "Plan a 7-day campaign for Tidewater (first supervised job). {more}"
            )),
            (
                "Plan a 7-day campaign for Tidewater (first supervised job)".into(),
                more.trim().into()
            )
        );
        // a name's full stop, a question, a quote
        assert_eq!(
            split(&format!("Ask Dr. Okonjo about the J. Smith letter. {more}")).0,
            "Ask Dr. Okonjo about the J. Smith letter"
        );
        assert_eq!(
            split(&format!("Does it sound like us? {more}")).0,
            "Does it sound like us?"
        );
        assert_eq!(
            split(&format!(
                "Answer \"Where are you?\" Then write it down. {more}"
            ))
            .0,
            "Answer \"Where are you?\""
        );
        // a clause, when the sentence itself is too long
        let (line, rest) = split(&format!(
            "Tidy the workshop: {}",
            "and then the shed ".repeat(9)
        ));
        assert_eq!(line, "Tidy the workshop");
        assert!(rest.starts_with("and then the shed"), "{rest}");
        // nothing ends inside a bracket
        assert_eq!(
            split(&format!(
                "Tidy the shop (first: the bench. Then the rest) today. {more}"
            ))
            .0,
            "Tidy the shop (first: the bench. Then the rest) today"
        );
        // other scripts end a sentence without a space
        assert_eq!(
            split(&format!(
                "春の計画を立てる。{}",
                "公開ページだけを使う。".repeat(14)
            ))
            .0,
            "春の計画を立てる。"
        );
    }

    #[test]
    fn test_what_done_means_goes_behind_the_line_or_below_the_note() {
        let work = |text: &str, note, when: &str| {
            let split = split_work(text, note, when);
            (split.line, split.rest.unwrap_or_default())
        };
        assert_eq!(
            work("Sort the photos", None, "by year"),
            ("Sort the photos (done when: by year)".into(), String::new())
        );
        assert_eq!(
            work("Sort the photos", Some("The blue box."), " by year "),
            (
                "Sort the photos".into(),
                "The blue box.\n\nDone when: by year".into()
            )
        );
        let when = "every photo is in the folder of its year and ".repeat(3);
        assert_eq!(
            work("Sort the photos", None, &when),
            (
                "Sort the photos".into(),
                format!("Done when: {}", when.trim())
            )
        );
        assert_eq!(
            work("Sort the photos", None, ""),
            ("Sort the photos".into(), String::new())
        );
    }

    #[test]
    fn test_what_has_no_line_of_its_own_is_cut_and_kept_whole() {
        for text in [
            "word ".repeat(60).trim().to_string(),
            "- milk\n- eggs\n- bread".to_string(),
            "Hi,\nplease look at the numbers from last week and tell me what you think".to_string(),
            "x".repeat(300),
            format!("See @[Someone With A Long Name] {}", "about it ".repeat(20)),
        ] {
            let (line, rest) = split(&text);
            assert!(size(&line) <= TASK_LINE_CHARS, "{line}");
            assert!(!line.contains('\n'), "{line}");
            assert_eq!(rest, text.trim());
        }
        assert_eq!(split("- milk\n- eggs").0, "milk");
        // never in the middle of a name
        let near = "a".repeat(20)
            + " "
            + &"b ".repeat(42)
            + "@[Priya Okonjo Of The Harbour Office] and more of it";
        assert!(!split(&near).0.contains("@["), "{}", split(&near).0);
    }

    #[test]
    fn test_every_word_is_in_the_line_or_the_note() {
        for text in [
            "One. Two words. This is the third sentence and it is rather longer than the others, \
             long enough to go over the limit by itself.",
            "To do:\nbuy a stamp\n\npost it",
            "Write it up — shorter than last time, with one picture, and send it round before the \
             weekend so that everyone can read it on the train home",
            "1) first\n2) second",
        ] {
            let split = split_task(text);
            let words = |t: &str| {
                t.split(|c: char| !c.is_alphanumeric())
                    .filter(|w| !w.is_empty())
                    .map(String::from)
                    .collect::<Vec<_>>()
            };
            let mut kept = words(&split.line);
            kept.extend(words(split.rest.as_deref().unwrap_or("")));
            for word in words(text) {
                assert!(kept.contains(&word), "{word} is gone from {split:?}");
            }
        }
    }

    fn store() -> (tempfile::TempDir, Home, Store, Actor) {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at(dir.path().join("home"));
        home.init().unwrap();
        let store = Store::open(&home.db_path()).unwrap();
        (dir, home, store, Actor::new("human:test"))
    }

    fn here(now: &TaskText) -> &NoteText {
        match &now.note {
            TaskNote::Here(note) => note,
            other => panic!("no note to read: {other:?}"),
        }
    }

    fn words(text: &str) -> TaskEdit<'_> {
        TaskEdit {
            text: Some(text),
            ..Default::default()
        }
    }

    fn note<'a>(text: &'a str, version: Option<i64>) -> TaskEdit<'a> {
        TaskEdit {
            note: Some(NoteEdit {
                id: None,
                text: Some(text),
                version,
            }),
            ..Default::default()
        }
    }

    const LONG: &str = "Plan the spring campaign. Use public pages only, write three posts, keep \
        each one under a hundred words, and say which picture goes with which post and why.";

    #[test]
    fn test_a_long_text_becomes_a_line_and_a_note() {
        let (_dir, home, store, me) = store();
        let new = NewTask {
            text: LONG,
            note: Some("And a letter."),
            scope: "work",
            ..Default::default()
        };
        let made = store.add_task_text(&me, &home, &new).unwrap();
        assert!(made.split);
        assert_eq!(made.line, "Plan the spring campaign");
        let held = here(&made);
        assert!(
            held.text.starts_with("Use public pages only"),
            "{}",
            held.text
        );
        assert!(held.text.ends_with("\n\nAnd a letter."), "{}", held.text);
        assert_eq!(held.title, "Plan the spring campaign");
        assert_eq!(held.scope, "work");
        assert_eq!(held.writer, NoteWriter::Owner);
        let task = store.task(&made.id).unwrap().unwrap();
        assert_eq!(task.description, "Plan the spring campaign");
        assert_eq!(
            store.task_note_marks(std::slice::from_ref(&task)).unwrap()[&made.id],
            NoteMark::Here(held.id.clone())
        );

        // an agent's words are an agent's note
        let agent = Actor::new("agent:key:planner");
        let made = store
            .add_task_text(&agent, &home, &NewTask { note: None, ..new })
            .unwrap();
        assert_eq!(here(&made).writer, NoteWriter::Agent);

        // and a task that can't be made leaves no note behind
        let before = store.list_notes(None, 50).unwrap().len();
        for wrong in [
            NewTask {
                kind: "nonsense",
                ..new
            },
            NewTask { text: " ", ..new },
        ] {
            assert!(store.add_task_text(&me, &home, &wrong).is_err());
        }
        assert_eq!(store.list_notes(None, 50).unwrap().len(), before);
    }

    #[test]
    fn test_a_note_is_changed_only_as_it_was_read() {
        let (_dir, home, store, me) = store();
        let edit = |id: &str, edit: &TaskEdit| store.edit_task_text(&me, &home, id, edit);
        let new = NewTask {
            text: "Buy milk",
            ..Default::default()
        };
        let made = store.add_task_text(&me, &home, &new).unwrap();
        assert_eq!(made.note, TaskNote::None);
        let id = made.id.as_str();
        let stamp = || store.task(id).unwrap().unwrap().updated_at;
        let before = stamp();
        let with = edit(id, &note("The blue one.", None)).unwrap();
        let first = here(&with).clone();
        assert!(
            stamp() > before,
            "other nodes would never hear of its having one"
        );

        // somebody else was there first
        for version in [None, Some(0), Some(first.version + 1)] {
            let err = edit(id, &note("The red one.", version)).unwrap_err();
            assert!(err.is::<NoteConflict>(), "{err}");
        }
        // the line changes, the note's name with it, and its text stays
        let renamed = edit(id, &words("Buy oat milk")).unwrap();
        let now = here(&renamed);
        assert_eq!(
            (now.title.as_str(), now.text.as_str()),
            ("Buy oat milk", "The blue one.")
        );
        assert_eq!(now.version, first.version + 1);

        // a longer text goes before what the note says
        let longer = edit(id, &words("Buy oat milk\nTwo of them.")).unwrap();
        assert!(longer.split);
        assert_eq!(here(&longer).text, "Two of them.\n\nThe blue one.");

        // taken off: gone from the task and from the notes
        let off = edit(id, &note("  ", Some(here(&longer).version))).unwrap();
        assert_eq!(off.note, TaskNote::None);
        assert!(store.list_notes(None, 50).unwrap().is_empty());
        assert!(store.task(id).unwrap().unwrap().linked_note.is_none());
        let err = edit(id, &note("The red one.", Some(first.version))).unwrap_err();
        assert!(err.is::<NoteConflict>(), "{err}");

        // nor in place of another one, at the same version, that came since
        let red = edit(id, &note("The red one.", None)).unwrap();
        let red = here(&red);
        let read = |it: Option<&str>| {
            let mut by = note("The last word.", Some(red.version));
            by.note.as_mut().unwrap().id = Some(it);
            edit(id, &by)
        };
        for other in [first.id.as_deref(), None] {
            assert!(read(other).unwrap_err().is::<NoteConflict>());
        }
        let now = read(red.id.as_deref()).unwrap();
        assert_eq!(here(&now).text, "The last word.");
    }

    /// Where its line ends is looked for in the first words alone: a text
    /// without one full stop took hours when all of it was read again for
    /// every word.
    #[test]
    fn test_a_very_long_line_is_split_at_once() {
        let long = "the boats (all of them), ".repeat(80_000);
        let split = split_task(&long);
        assert!(size(&split.line) <= TASK_LINE_CHARS, "{}", split.line);
        assert!(size(&split.rest.unwrap()) > 1_900_000);
    }

    /// A row from before says what it said: its words beyond the line are its
    /// note, and the first change of either makes them one.
    #[test]
    fn test_a_long_row_from_before_keeps_every_word() {
        let (_dir, home, store, me) = store();
        let add = |actor: &Actor, text: &str| {
            let id = store
                .add_task(
                    actor,
                    "plain",
                    text,
                    None,
                    None,
                    "one-time",
                    "personal",
                    None,
                    None,
                    &[],
                )
                .unwrap();
            store.task(&id).unwrap().unwrap()
        };
        let read = |task: &TaskRow| store.task_text(&home, task).unwrap();
        for (actor, writer) in [
            (&me, NoteWriter::Owner),
            (&Actor::new("agent:key:planner"), NoteWriter::Agent),
        ] {
            let task = add(actor, LONG);
            let shown = read(&task);
            assert_eq!(shown.line, "Plan the spring campaign");
            assert_eq!((here(&shown).version, &here(&shown).id), (0, &None));
            assert!(here(&shown).text.starts_with("Use public pages only"));
            assert_eq!(here(&shown).writer, writer);
            assert_eq!(
                store.task_note_marks(std::slice::from_ref(&task)).unwrap()[&task.id],
                NoteMark::Here(None)
            );
            // something else about it changes: its text stays as it is
            for other in [
                words(LONG),
                TaskEdit {
                    status: Some("backlog"),
                    ..Default::default()
                },
            ] {
                let other = TaskEdit {
                    status: Some("backlog"),
                    ..other
                };
                store.edit_task_text(&me, &home, &task.id, &other).unwrap();
                let now = store.task(&task.id).unwrap().unwrap();
                assert_eq!(now.description, LONG);
            }
            // its line changes: the rest is its note now
            let edited = store
                .edit_task_text(&me, &home, &task.id, &words("Plan the autumn campaign"))
                .unwrap();
            assert_eq!(edited.line, "Plan the autumn campaign");
            assert_eq!(here(&edited).text, here(&shown).text);
            assert!(here(&edited).id.is_some());
            assert_eq!(here(&edited).writer, writer);
        }
        // or the note does: the row is its line from then on
        let task = add(&me, LONG);
        let edited = store
            .edit_task_text(&me, &home, &task.id, &note("Two posts.", Some(0)))
            .unwrap();
        assert_eq!(edited.line, "Plan the spring campaign");
        assert_eq!(here(&edited).text, "Two posts.");
        // a whole new text takes the place of the old one
        let task = add(&me, LONG);
        let text = LONG.replace("three posts", "two posts");
        let edited = store
            .edit_task_text(&me, &home, &task.id, &words(&text))
            .unwrap();
        assert_eq!(edited.line, "Plan the spring campaign");
        assert_eq!(
            here(&edited).text.matches("posts").count(),
            1,
            "said once: {}",
            here(&edited).text
        );
        // a line that grew past its length isn't one: what the row said stays
        let task = add(&me, LONG);
        let grown = format!(
            "{} for the boats in the harbour",
            "Plan the spring campaign ".repeat(5)
        );
        let edited = store
            .edit_task_text(&me, &home, &task.id, &words(&grown))
            .unwrap();
        let text = &here(&edited).text;
        let shown = format!("{} {text}", edited.line);
        assert!(shown.contains("boats in the harbour"), "{shown}");
        assert!(text.contains("\n\nUse public pages only"), "{text}");

        // one that has a note of its own too: both are shown, and kept
        let task = add(&me, LONG);
        let own = store
            .create_note(
                &me,
                &home,
                "Pictures",
                "In the blue box.",
                &[],
                "personal",
                None,
            )
            .unwrap();
        store.set_task_note(&me, &task.id, Some(&own)).unwrap();
        let task = store.task(&task.id).unwrap().unwrap();
        assert!(read(&task).rest.unwrap().starts_with("Use public pages"));
        let edited = store
            .edit_task_text(&me, &home, &task.id, &words("Plan it all again"))
            .unwrap();
        assert!(edited.rest.is_none());
        let text = &here(&edited).text;
        assert!(text.starts_with("Use public pages"), "{text}");
        assert!(text.ends_with("\n\nIn the blue box."), "{text}");

        // the phone writes a reminder's text again: shown, never moved
        store
            .reminder_upsert(&me, "r1", LONG, None, false, Some("Home"))
            .unwrap();
        let tasks = store.list_tasks(Some("open"), 10).unwrap();
        let task = tasks.iter().find(|t| t.id.starts_with(REMINDER)).unwrap();
        assert_eq!(read(task).note, TaskNote::None);
        assert!(read(task).rest.is_some());
        let edited = store
            .edit_task_text(&me, &home, &task.id, &note("Ask Priya.", None))
            .unwrap();
        assert_eq!(here(&edited).text, "Ask Priya.");
        assert!(edited.rest.is_some());
        assert_eq!(store.task(&task.id).unwrap().unwrap().description, LONG);
    }

    /// No `#` in words an agent wrote means anything, not even when its note is
    /// made of them.
    #[test]
    fn test_an_agents_words_are_never_read_for_tags() {
        let (_dir, home, store, me) = store();
        let text = format!("Fix the #7 and #urgent things. {LONG} #daily");
        super::super::tasks::insert_plain_task(
            &store.lock(),
            &me,
            "tk_theirs",
            &text,
            "personal",
            None,
        )
        .unwrap();
        let edited = store
            .edit_task_text(&me, &home, "tk_theirs", &note("Only that.", Some(0)))
            .unwrap();
        assert_eq!(edited.line, "Fix the #7 and #urgent things");
        let task = store.task("tk_theirs").unwrap().unwrap();
        assert_eq!(task.description, "Fix the #7 and #urgent things");
        assert!(task.tags.is_empty(), "{:?}", task.tags);
    }

    #[test]
    fn test_a_note_in_the_vault_says_only_that_it_is_there() {
        let (_dir, home, store, me) = store();
        let new = NewTask {
            text: "Call the clinic",
            note: Some("About the results."),
            ..Default::default()
        };
        let made = store.add_task_text(&me, &home, &new).unwrap();
        let held = here(&made).clone();
        let note_id = held.id.as_deref().unwrap();
        store
            .update_note(
                &me,
                &home,
                note_id,
                None,
                None,
                None,
                Some("private"),
                held.version,
            )
            .unwrap();
        let task = || store.task(&made.id).unwrap().unwrap();
        assert_eq!(
            store.task_text(&home, &task()).unwrap().note,
            TaskNote::Hidden
        );
        assert_eq!(
            store.task_note_marks(&[task()]).unwrap()[&made.id],
            NoteMark::Hidden
        );
        let err = store
            .edit_task_text(&me, &home, &made.id, &note("New.", Some(held.version + 1)))
            .unwrap_err();
        assert!(err.is::<NoteOutOfReach>(), "{err}");
        // its words can still change: what has no place in the note stays
        let edited = store
            .edit_task_text(
                &me,
                &home,
                &made.id,
                &words("Call the clinic again #urgent\nBefore noon."),
            )
            .unwrap();
        assert_eq!(edited.line, "Call the clinic again");
        assert_eq!(edited.rest.as_deref(), Some("Before noon."));
        assert!(!edited.split);
        assert_eq!(task().tags, ["urgent"]);
        assert_eq!(task().linked_note.as_deref(), Some(note_id));
        // the whole text again, with another line: what it says twice stands once
        for (line, text) in [
            ("Call them again", "Call them again\nBefore noon."),
            ("Call the clinic again", "Call the clinic again"),
        ] {
            let edited = store
                .edit_task_text(&me, &home, &made.id, &words(text))
                .unwrap();
            assert_eq!(edited.line, line);
            assert_eq!(edited.rest.as_deref(), Some("Before noon."), "{text}");
        }
        // gone for good is no note; one that never arrived is said to be missing
        store
            .set_note_status(&me, &home, note_id, "deleted")
            .unwrap();
        let gone = store.task_text(&home, &task()).unwrap();
        assert_eq!(here(&gone).text, "Before noon.");
        let elsewhere = TaskRow {
            linked_note: Some("nt_elsewhere".into()),
            ..task()
        };
        let missing = store.task_text(&home, &elsewhere).unwrap();
        assert_eq!(missing.note, TaskNote::Missing);
        assert_eq!(missing.rest.as_deref(), Some("Before noon."));
    }

    #[test]
    fn test_attaching_checks_both_and_a_note_goes_on_with_a_task_that_repeats() {
        let (_dir, home, store, me) = store();
        let own = store
            .create_note(
                &me,
                &home,
                "How to water them",
                "A cup each.",
                &[],
                "personal",
                None,
            )
            .unwrap();
        let made = store
            .add_task_text(
                &me,
                &home,
                &NewTask {
                    text: "Water the plants",
                    frequency: "weekly",
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(store
            .set_task_note(&me, &made.id, Some("nt_nothing"))
            .is_err());
        assert!(store.set_task_note(&me, "tk_nothing", Some(&own)).is_err());
        store.set_task_note(&me, &made.id, Some(&own)).unwrap();

        let done = store.complete_task(&me, &home, &made.id, None).unwrap();
        let next = store.task(&done.next_task_id.unwrap()).unwrap().unwrap();
        let carried = store.task_text(&home, &next).unwrap();
        let held = here(&carried);
        assert_eq!(held.id.as_deref(), Some(own.as_str()));
        assert_eq!(held.title, "How to water them", "a name of its own stays");
        let row = || store.note_uncounted(&home, &own).unwrap().unwrap().0;
        assert_eq!(row().linked_task.as_deref(), Some(next.id.as_str()));

        // taken off the task, it stays among the notes: it was there before
        let off = store
            .edit_task_text(&me, &home, &next.id, &note("", Some(held.version)))
            .unwrap();
        assert_eq!(off.note, TaskNote::None);
        assert_eq!(row().status, "active");
    }

    /// The memory of a finished task is named by its line, and names its note
    /// unless that is in the vault or another area.
    #[test]
    fn test_the_memory_of_a_finished_task_names_its_note() {
        let (_dir, home, store, me) = store();
        let new = NewTask {
            text: "Call the clinic",
            note: Some("About the results."),
            ..Default::default()
        };
        let memory = |scope: Option<&str>| {
            let made = store.add_task_text(&me, &home, &new).unwrap();
            let note = here(&made);
            let (id, version) = (note.id.as_deref().unwrap(), note.version);
            if scope.is_some() {
                store
                    .update_note(&me, &home, id, None, None, None, scope, version)
                    .unwrap();
            }
            let done = store.complete_task(&me, &home, &made.id, None).unwrap();
            let episode = store.episode(&done.episode_id).unwrap().unwrap();
            let path = home.root().join(episode.content_ref.as_deref().unwrap());
            (episode.title, std::fs::read_to_string(path).unwrap())
        };
        let (title, body) = memory(None);
        assert_eq!(title, "Call the clinic");
        assert!(body.contains("note: Call the clinic"), "{body}");
        assert!(!body.contains("results"));
        for scope in ["private", "health"] {
            let (_, body) = memory(Some(scope));
            assert!(!body.contains("note:"), "{body}");
        }
        let old = store
            .add_task(
                &me,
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
            .unwrap();
        let done = store.complete_task(&me, &home, &old, None).unwrap();
        let episode = store.episode(&done.episode_id).unwrap().unwrap();
        assert_eq!(episode.title, super::task_line(LONG));
    }

    /// For a key that may not read notes a task's note is out of reach.
    #[test]
    fn test_reads_without_notes() {
        let (_dir, home, store, me) = store();
        let new = NewTask {
            text: "Call the clinic",
            note: Some("About the results."),
            ..Default::default()
        };
        let made = store.add_task_text(&me, &home, &new).unwrap();
        let task = store.task(&made.id).unwrap().unwrap();
        {
            let _scope = super::super::capture_read_scope().without_notes().enter();
            let now = store.task_text(&home, &task).unwrap();
            assert_eq!(now.note, TaskNote::Hidden);
            let marks = store.task_note_marks(std::slice::from_ref(&task)).unwrap();
            assert_eq!(marks[&made.id], NoteMark::Hidden);
            assert!(store.list_notes(None, 10).unwrap().is_empty());
        }
        assert_eq!(store.task_text(&home, &task).unwrap().note, made.note);
    }

    #[test]
    fn test_two_notes_of_one_title_are_two_files() {
        let (_dir, home, store, me) = store();
        let new = NewTask {
            text: "Notes",
            note: Some("One."),
            ..Default::default()
        };
        let a = store.add_task_text(&me, &home, &new).unwrap();
        let b = store.add_task_text(&me, &home, &new).unwrap();
        let slug = |made: &TaskText| {
            store
                .note_uncounted(&home, here(made).id.as_deref().unwrap())
                .unwrap()
                .unwrap()
                .0
                .slug
        };
        assert!(slug(&a).starts_with("notes-"), "{}", slug(&a));
        assert_ne!(slug(&a)[..14], slug(&b)[..14]);
    }
}
