//! WHAT THE OWNER TOLD AN AGENT (v91, `agent_guidance`): how it is to work
//! and what it is to know, in the owner's own words. The daemon's
//! `agents/memory.rs` puts it in front of every job and every answer of that
//! agent, wherever it runs.
//!
//! - ONLY THE OWNER'S OWN WORDS are ever written here. Who may call is the
//!   daemon's to check; nothing an agent, an app, a document or another
//!   person wrote has a way in.
//! - IT GRANTS NOTHING: nothing that decides access, approval or a recipient
//!   reads this table.
//! - A ROW PER THING SAID, on the operational mirror: what is said on two
//!   nodes at once is all kept, where one value per agent would lose a side.
//!   Changing words is a new row that replaces the old one. Taking something
//!   back is a state, never a delete: a tombstone beats a row of its second,
//!   so putting it back could stay on one node.
//! - THE NEWER HOLDS: `created_at` is when something was said (a message's
//!   own time, when it was said in a messaging channel: it can be written a
//!   good while later). It never changes, and no two of one agent's share it
//!   where they were written. So the same words said again, with something
//!   else said in between, are a new row in place of the old one: that other
//!   thing would go on holding over them.

use anyhow::{bail, Result};
use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;
use serde_json::json;

use super::repair::stamp_after;
use super::{record_mutation, Actor, Store};
use crate::time::now_utc;

/// The longest thing told at once.
pub const GUIDANCE_CHARS: usize = 600;
/// The most an agent keeps in mind, all of it together.
pub const GUIDANCE_ALL_CHARS: usize = 4000;

pub(crate) const DDL: &str = "
    CREATE TABLE IF NOT EXISTS agent_guidance (
        id TEXT PRIMARY KEY,
        agent_id TEXT NOT NULL,
        words TEXT NOT NULL,
        via TEXT NOT NULL DEFAULT '',
        place TEXT NOT NULL DEFAULT '',
        state TEXT NOT NULL DEFAULT 'live',
        replaces TEXT,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    );
    CREATE INDEX IF NOT EXISTS idx_agent_guidance_agent
        ON agent_guidance(agent_id, state, created_at);";

const COLS: &str = "id, agent_id, words, via, place, state, replaces, created_at, updated_at";

/// One thing the owner told an agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Guidance {
    pub id: String,
    pub agent_id: String,
    pub words: String,
    /// The messaging channel it was said in, empty for Hearthloom itself,
    /// and the place there, by the provider's id.
    pub via: String,
    pub place: String,
    /// The agent goes by it. Only `live` is: a state this build doesn't
    /// know is not.
    pub live: bool,
    /// The one whose place it took.
    pub replaces: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Default)]
pub struct NewGuidance {
    pub agent: String,
    pub words: String,
    pub via: String,
    pub place: String,
    /// When it was said, if that isn't now (RFC 3339, UTC, seconds).
    pub at: Option<String>,
    pub replaces: Option<String>,
}

/// What came of telling an agent something.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Told {
    Kept(Guidance),
    /// It had been told that already, in these words, and nothing since.
    Known(Guidance),
}

impl Told {
    pub fn row(&self) -> &Guidance {
        match self {
            Told::Kept(row) | Told::Known(row) => row,
        }
    }
}

fn row_of(r: &rusqlite::Row<'_>) -> rusqlite::Result<Guidance> {
    Ok(Guidance {
        id: r.get(0)?,
        agent_id: r.get(1)?,
        words: r.get(2)?,
        via: r.get(3)?,
        place: r.get(4)?,
        live: r.get::<_, String>(5)? == "live",
        replaces: r.get(6)?,
        created_at: r.get(7)?,
        updated_at: r.get(8)?,
    })
}

pub(super) fn one(conn: &Connection, id: &str) -> Result<Option<Guidance>> {
    conn.query_row(
        &format!("SELECT {COLS} FROM agent_guidance WHERE id = ?1"),
        [id],
        row_of,
    )
    .optional()
    .map_err(Into::into)
}

/// An agent's rows, the newest first.
fn of(conn: &Connection, agent: &str) -> Result<Vec<Guidance>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLS} FROM agent_guidance WHERE agent_id = ?1
         ORDER BY created_at DESC, id DESC"
    ))?;
    let rows = stmt.query_map([agent], row_of)?;
    rows.collect::<std::result::Result<_, _>>()
        .map_err(Into::into)
}

fn a_second_past(at: &str) -> Result<String> {
    let at = chrono::DateTime::parse_from_rfc3339(at)?.with_timezone(&chrono::Utc);
    let next = at + chrono::Duration::seconds(1);
    Ok(next.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
}

/// Words as they are compared: case, spacing and the full stop aside.
fn same_words(a: &str, b: &str) -> bool {
    let bare = |words: &str| {
        let words: Vec<String> = words.split_whitespace().map(str::to_lowercase).collect();
        words.join(" ").trim_end_matches('.').to_string()
    };
    bare(a) == bare(b)
}

/// Is there room for `words` beside what it keeps in mind already?
fn fits(live: &[&Guidance], words: &str) -> Result<()> {
    let held: usize = live.iter().map(|g| g.words.chars().count()).sum();
    let all = held + words.chars().count();
    if all > GUIDANCE_ALL_CHARS {
        bail!(
            "that would be more than an agent can keep in mind ({all} characters, the most is \
             {GUIDANCE_ALL_CHARS}): remove something it no longer needs first"
        );
    }
    Ok(())
}

/// Its state from now on, stamped past the one it had.
fn now_is(conn: &Connection, actor: &Actor, row: &Guidance, live: bool) -> Result<()> {
    let at = stamp_after(&row.updated_at);
    conn.execute(
        "UPDATE agent_guidance SET state = ?2, updated_at = ?3 WHERE id = ?1",
        rusqlite::params![row.id, if live { "live" } else { "removed" }, at],
    )?;
    super::journal_row(
        conn,
        actor,
        "agent_guidance",
        "agent_guidance",
        &row.id,
        "update",
    )?;
    let kind = match live {
        true => "agent_guidance_restored",
        false => "agent_guidance_removed",
    };
    record_mutation(
        conn,
        actor,
        kind,
        &format!("{kind}:{}:{at}", row.id),
        &json!({"id": row.id, "agent": row.agent_id}),
    )?;
    Ok(())
}

/// Everything an agent was told goes with it, on every node.
pub(super) fn forget_all(conn: &Connection, actor: &Actor, agent: &str) -> Result<()> {
    for row in of(conn, agent)? {
        let post = super::row_as_json(conn, "agent_guidance", &row.id)?;
        let at = std::cmp::max(now_utc(), row.updated_at);
        super::journal_op_at(
            conn,
            actor,
            "agent_guidance",
            &row.id,
            "delete",
            post.as_ref(),
            &at,
        )?;
        conn.execute("DELETE FROM agent_guidance WHERE id = ?1", [&row.id])?;
    }
    Ok(())
}

/// Add what the owner said, in the caller's transaction (which commits).
pub(super) fn add(conn: &Connection, actor: &Actor, new: &NewGuidance) -> Result<Told> {
    let words = new.words.trim();
    if words.is_empty() {
        bail!("say what it should remember");
    }
    let long = words.chars().count();
    if long > GUIDANCE_CHARS {
        bail!(
            "that is {long} characters, and the most at once is {GUIDANCE_CHARS}: say it \
             shorter, or in two parts"
        );
    }
    let all = of(conn, &new.agent)?;
    let replaced = match new.replaces.as_deref() {
        None => None,
        Some(id) => match all.iter().find(|g| g.id == id) {
            Some(held) if held.live => Some(held),
            Some(_) => bail!("that was taken back already"),
            None => bail!("it was never told that"),
        },
    };
    let others: Vec<&Guidance> = all
        .iter()
        .filter(|g| g.live && replaced.is_none_or(|r| r.id != g.id))
        .collect();
    // which of two holds must never hang on their being said within one
    // second, as these stamps count
    let now = now_utc();
    let mut said = new.at.clone().unwrap_or_else(|| now.clone());
    while all.iter().any(|g| g.created_at == said) {
        said = a_second_past(&said)?;
    }
    let (same, others): (Vec<&Guidance>, Vec<&Guidance>) = others
        .into_iter()
        .partition(|g| same_words(&g.words, words));
    // what goes for these words: the ones they change, and the same ones
    // said before
    let mut goes: Vec<&Guidance> = replaced.into_iter().collect();
    if let Some(held) = same.first() {
        let since = |g: &&Guidance| held.created_at < g.created_at && g.created_at < said;
        if !others.iter().any(since) {
            for old in goes {
                now_is(conn, actor, old, false)?;
            }
            return Ok(Told::Known((*held).clone()));
        }
        goes.extend(&same);
    }
    fits(&others, words)?;
    let id = format!("gd_{}", uuid::Uuid::new_v4().simple());
    conn.execute(
        "INSERT INTO agent_guidance (id, agent_id, words, via, place, state, replaces,
             created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, 'live', ?6, ?7, ?8)",
        rusqlite::params![
            id,
            new.agent,
            words,
            new.via,
            new.place,
            goes.first().map(|old| &old.id),
            said,
            now
        ],
    )?;
    super::journal_row(
        conn,
        actor,
        "agent_guidance",
        "agent_guidance",
        &id,
        "create",
    )?;
    record_mutation(
        conn,
        actor,
        "agent_guidance_added",
        &format!("agent_guidance_added:{id}"),
        &json!({"id": id, "agent": new.agent, "via": new.via}),
    )?;
    for old in goes {
        now_is(conn, actor, old, false)?;
    }
    match one(conn, &id)? {
        Some(row) => Ok(Told::Kept(row)),
        None => bail!("what it was told vanished after the write"),
    }
}

/// `Store::agent_guidance_remove`, in the caller's transaction.
pub(super) fn take_back(conn: &Connection, actor: &Actor, id: &str) -> Result<Option<Guidance>> {
    let Some(held) = one(conn, id)? else {
        return Ok(None);
    };
    if held.live {
        now_is(conn, actor, &held, false)?;
    }
    one(conn, id)
}

/// `Store::agent_guidance_restore`, in the caller's transaction.
pub(super) fn put_back(conn: &Connection, actor: &Actor, id: &str) -> Result<Option<Guidance>> {
    let Some(held) = one(conn, id)? else {
        return Ok(None);
    };
    if !held.live {
        let all = of(conn, &held.agent_id)?;
        let live: Vec<&Guidance> = all.iter().filter(|g| g.live).collect();
        if live.iter().any(|g| same_words(&g.words, &held.words)) {
            bail!("it goes by the same words already");
        }
        fits(&live, &held.words)?;
        now_is(conn, actor, &held, true)?;
    }
    one(conn, id)
}

impl Store {
    /// What an agent goes by, the newest first.
    pub fn agent_guidance(&self, agent: &str) -> Result<Vec<Guidance>> {
        let mut rows = of(&self.lock(), agent)?;
        rows.retain(|g| g.live);
        Ok(rows)
    }

    /// What was taken back, the latest first.
    pub fn agent_guidance_removed(&self, agent: &str) -> Result<Vec<Guidance>> {
        let mut rows = of(&self.lock(), agent)?;
        rows.retain(|g| !g.live);
        rows.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        Ok(rows)
    }

    pub fn agent_guidance_get(&self, id: &str) -> Result<Option<Guidance>> {
        one(&self.lock(), id)
    }

    /// THE OWNER TELLS AN AGENT SOMETHING. The caller has made sure the words
    /// are the owner's own. The limits are counted in this transaction.
    pub fn agent_guidance_add(&self, actor: &Actor, new: &NewGuidance) -> Result<Told> {
        let mut conn = self.lock();
        let conn = conn.transaction()?;
        let told = add(&conn, actor, new)?;
        conn.commit()?;
        Ok(told)
    }

    /// Take something back: it goes by it no longer. None when it was never
    /// told that; what was taken back already stays so.
    pub fn agent_guidance_remove(&self, actor: &Actor, id: &str) -> Result<Option<Guidance>> {
        let mut conn = self.lock();
        let conn = conn.transaction()?;
        let row = take_back(&conn, actor, id)?;
        conn.commit()?;
        Ok(row)
    }

    /// Put it back, where it stood: what was said since still holds over it.
    pub fn agent_guidance_restore(&self, actor: &Actor, id: &str) -> Result<Option<Guidance>> {
        let mut conn = self.lock();
        let conn = conn.transaction()?;
        let row = put_back(&conn, actor, id)?;
        conn.commit()?;
        Ok(row)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::Home;

    fn owner() -> Actor {
        Actor::new("human:dashboard")
    }

    fn said(agent: &str, words: &str) -> NewGuidance {
        NewGuidance {
            agent: agent.into(),
            words: words.into(),
            ..Default::default()
        }
    }

    fn tell(s: &Store, agent: &str, words: &str) -> Guidance {
        let told = s.agent_guidance_add(&owner(), &said(agent, words)).unwrap();
        told.row().clone()
    }

    fn goes_by(s: &Store, agent: &str) -> Vec<String> {
        let rows = s.agent_guidance(agent).unwrap();
        rows.into_iter().map(|g| g.words).collect()
    }

    struct Node(Store, Home);

    impl Node {
        /// Everything mirrored goes to `to`, its journal and then its rows,
        /// as the sync sends them.
        fn sends(&self, to: &Node) {
            let peer = Actor::new("peer:one");
            let journal = self.0.journal_export(0, 1000).unwrap();
            to.0.apply_journal(&peer, &journal).unwrap();
            let rows = self.0.export_operational(&self.1).unwrap();
            to.0.apply_operational(&to.1, &rows).unwrap();
        }
    }

    fn two_nodes(tmp: &tempfile::TempDir) -> (Node, Node) {
        let node = |name: &str| {
            let home = Home::at(tmp.path().join(name));
            home.init().unwrap();
            Node(Store::open_in_memory().unwrap(), home)
        };
        (node("a"), node("b"))
    }

    #[test]
    fn test_a_v90_file_gets_the_table() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("db");
        let s = Store::open(&path).unwrap();
        s.lock()
            .execute_batch("DROP TABLE agent_guidance; PRAGMA user_version = 90;")
            .unwrap();
        drop(s);
        let s = Store::open(&path).unwrap();
        tell(&s, "ag_one", "Keep it short.");
        // and a file that has it already opens as it is
        s.lock().execute_batch("PRAGMA user_version = 90;").unwrap();
        drop(s);
        let s = Store::open(&path).unwrap();
        assert_eq!(goes_by(&s, "ag_one"), ["Keep it short."]);
    }

    #[test]
    fn test_the_newest_comes_first_and_only_to_its_own_agent() {
        let s = Store::open_in_memory().unwrap();
        // all within one second: the order must not hang on the clock
        for words in [
            "Write long posts.",
            "Write short posts.",
            "Always cite a source.",
        ] {
            tell(&s, "ag_one", words);
        }
        tell(&s, "ag_two", "Count in metres.");
        assert_eq!(
            goes_by(&s, "ag_one"),
            [
                "Always cite a source.",
                "Write short posts.",
                "Write long posts."
            ]
        );
        assert_eq!(goes_by(&s, "ag_two"), ["Count in metres."]);
        assert!(goes_by(&s, "ag_three").is_empty());
        // written late, it stands where it was said
        let mut late = said("ag_two", "Count in feet.");
        late.at = Some("2026-01-01T10:00:00Z".into());
        late.via = "slack".into();
        let late = s.agent_guidance_add(&owner(), &late).unwrap();
        assert_eq!(late.row().created_at, "2026-01-01T10:00:00Z");
        assert!(late.row().updated_at > late.row().created_at);
        assert_eq!(
            goes_by(&s, "ag_two"),
            ["Count in metres.", "Count in feet."]
        );
    }

    #[test]
    fn test_the_same_words_are_kept_once() {
        let s = Store::open_in_memory().unwrap();
        let first = tell(&s, "ag_one", "Write short posts.");
        let again = s
            .agent_guidance_add(&owner(), &said("ag_one", "  write  SHORT posts "))
            .unwrap();
        assert_eq!(again, Told::Known(first.clone()));
        assert_eq!(goes_by(&s, "ag_one"), ["Write short posts."]);
        // taken back, they can be said again
        s.agent_guidance_remove(&owner(), &first.id).unwrap();
        let anew = s
            .agent_guidance_add(&owner(), &said("ag_one", "Write short posts."))
            .unwrap();
        assert!(matches!(anew, Told::Kept(_)));
        // and then the old one has no place to go back to
        let why = s.agent_guidance_restore(&owner(), &first.id).unwrap_err();
        assert!(why.to_string().contains("same words"), "{why}");
    }

    /// Said again, the same words hold over what was said in between, told
    /// anew or as what another is changed to.
    #[test]
    fn test_the_same_words_again_are_the_newest() {
        let s = Store::open_in_memory().unwrap();
        let first = tell(&s, "ag_one", "Count in metres.");
        let feet = tell(&s, "ag_one", "Count in feet.");
        let again = said("ag_one", "count in METRES");
        let again = s.agent_guidance_add(&owner(), &again).unwrap();
        assert!(matches!(again, Told::Kept(_)), "{again:?}");
        assert_eq!(again.row().replaces.as_deref(), Some(first.id.as_str()));
        assert_eq!(goes_by(&s, "ag_one"), ["count in METRES", "Count in feet."]);
        assert_eq!(s.agent_guidance_removed("ag_one").unwrap()[0].id, first.id);

        // another one changed to say the same
        let yards = tell(&s, "ag_one", "Count in yards.");
        let mut change = said("ag_one", "Count in feet.");
        change.replaces = Some(yards.id.clone());
        let changed = s.agent_guidance_add(&owner(), &change).unwrap();
        assert_eq!(changed.row().replaces.as_deref(), Some(yards.id.as_str()));
        assert_eq!(goes_by(&s, "ag_one"), ["Count in feet.", "count in METRES"]);
        let gone: Vec<String> = (s.agent_guidance_removed("ag_one").unwrap())
            .into_iter()
            .map(|g| g.id)
            .collect();
        assert!(gone.contains(&yards.id) && gone.contains(&feet.id));

        // nothing holds over it any more: it is known
        (s.agent_guidance_remove(&owner(), &changed.row().id)).unwrap();
        let known = said("ag_one", "Count in metres");
        let known = s.agent_guidance_add(&owner(), &known).unwrap();
        assert_eq!(known, Told::Known(again.row().clone()));

        // what counts is when each was written, not when it got here
        for (words, when, kept) in [
            ("Count in metres.", "09:00", true),
            ("Count in feet.", "10:03", true),
            ("Count in metres.", "10:00", false),
            ("Count in metres.", "10:05", true),
        ] {
            let mut new = said("ag_two", words);
            new.at = Some(format!("2026-05-01T{when}:00Z"));
            let told = s.agent_guidance_add(&owner(), &new).unwrap();
            assert_eq!(matches!(told, Told::Kept(_)), kept, "{words} {when}");
        }
        assert_eq!(
            goes_by(&s, "ag_two"),
            ["Count in metres.", "Count in feet."]
        );
    }

    #[test]
    fn test_words_are_changed_by_saying_them_anew() {
        let s = Store::open_in_memory().unwrap();
        let old = tell(&s, "ag_one", "Write short posts.");
        tell(&s, "ag_one", "Always cite a source.");
        let mut new = said("ag_one", "Write posts of 100 words.");
        new.replaces = Some(old.id.clone());
        let new = s.agent_guidance_add(&owner(), &new).unwrap();
        assert_eq!(new.row().replaces.as_deref(), Some(old.id.as_str()));
        assert_eq!(
            goes_by(&s, "ag_one"),
            ["Write posts of 100 words.", "Always cite a source."]
        );
        let gone = s.agent_guidance_removed("ag_one").unwrap();
        assert_eq!(gone.len(), 1);
        assert_eq!(gone[0].id, old.id);
        // one that is gone, or another agent's, is replaced by nothing
        for (agent, id) in [
            ("ag_one", old.id.as_str()),
            ("ag_two", new.row().id.as_str()),
        ] {
            let mut third = said(agent, "Something else.");
            third.replaces = Some(id.into());
            assert!(s.agent_guidance_add(&owner(), &third).is_err());
        }
        assert!(goes_by(&s, "ag_two").is_empty());
    }

    #[test]
    fn test_what_was_taken_back_comes_back_where_it_stood() {
        let s = Store::open_in_memory().unwrap();
        let first = tell(&s, "ag_one", "Write short posts.");
        tell(&s, "ag_one", "Write long posts.");
        s.agent_guidance_remove(&owner(), &first.id).unwrap();
        assert_eq!(goes_by(&s, "ag_one"), ["Write long posts."]);
        let back = s.agent_guidance_restore(&owner(), &first.id).unwrap();
        assert!(back.unwrap().live);
        // what was said since still holds over it
        assert_eq!(
            goes_by(&s, "ag_one"),
            ["Write long posts.", "Write short posts."]
        );
        assert!(s
            .agent_guidance_remove(&owner(), "gd_none")
            .unwrap()
            .is_none());
        assert!(s
            .agent_guidance_restore(&owner(), "gd_none")
            .unwrap()
            .is_none());
    }

    #[test]
    fn test_the_limits_hold_and_say_what_to_do() {
        let s = Store::open_in_memory().unwrap();
        let why = |new: &NewGuidance| s.agent_guidance_add(&owner(), new).unwrap_err().to_string();
        assert!(why(&said("ag_one", " \n ")).contains("say what"));
        let long = "é".repeat(GUIDANCE_CHARS + 1);
        assert!(why(&said("ag_one", &long)).contains("the most at once is 600"));
        // full to the last character
        let mut ids = Vec::new();
        for i in 0..6 {
            let words = format!("{i}{}", "x".repeat(GUIDANCE_CHARS - 1));
            ids.push(tell(&s, "ag_one", &words).id);
        }
        tell(&s, "ag_one", &"y".repeat(400));
        let full = why(&said("ag_one", "z"));
        assert!(full.contains("remove something"), "{full}");
        // another agent has room of its own
        tell(&s, "ag_two", "z");
        // what goes makes room, and what was put in its place takes it
        s.agent_guidance_remove(&owner(), &ids[0]).unwrap();
        tell(&s, "ag_one", "z");
        let full = s.agent_guidance_restore(&owner(), &ids[0]).unwrap_err();
        assert!(full.to_string().contains("remove something"), "{full}");
        // a change is counted without what it replaces
        let mut change = said("ag_one", &"w".repeat(GUIDANCE_CHARS));
        change.replaces = Some(ids[1].clone());
        s.agent_guidance_add(&owner(), &change).unwrap();
    }

    /// A state a newer build may add is nothing this one goes by.
    #[test]
    fn test_only_live_is_gone_by() {
        let s = Store::open_in_memory().unwrap();
        let row = tell(&s, "ag_one", "Write short posts.");
        s.lock()
            .execute(
                "UPDATE agent_guidance SET state = 'asked' WHERE id = ?1",
                [&row.id],
            )
            .unwrap();
        assert!(goes_by(&s, "ag_one").is_empty());
    }

    /// Said on two nodes at once, all of it is kept; taken back on one, it is
    /// gone on both; and put back after that had arrived, it is back on both.
    #[test]
    fn test_two_nodes_keep_what_each_was_told() {
        let tmp = tempfile::tempdir().unwrap();
        let (a, b) = two_nodes(&tmp);
        let first = tell(&a.0, "ag_one", "Write short posts.");
        tell(&b.0, "ag_one", "Always cite a source.");
        a.sends(&b);
        b.sends(&a);
        let mut all = goes_by(&a.0, "ag_one");
        assert_eq!(all, goes_by(&b.0, "ag_one"));
        all.sort();
        assert_eq!(all, ["Always cite a source.", "Write short posts."]);
        b.0.agent_guidance_remove(&owner(), &first.id).unwrap();
        b.sends(&a);
        assert_eq!(goes_by(&a.0, "ag_one"), ["Always cite a source."]);
        a.0.agent_guidance_restore(&owner(), &first.id).unwrap();
        a.sends(&b);
        b.sends(&a);
        assert_eq!(goes_by(&a.0, "ag_one"), goes_by(&b.0, "ag_one"));
        assert_eq!(goes_by(&b.0, "ag_one").len(), 2);
        // a node without the table takes the rest, and all of it later
        b.0.lock().execute("DROP TABLE agent_guidance", []).unwrap();
        a.sends(&b);
        b.0.lock().execute_batch(DDL).unwrap();
        a.sends(&b);
        assert_eq!(goes_by(&a.0, "ag_one"), goes_by(&b.0, "ag_one"));
    }

    /// What an agent was told goes with it, on every node; a move takes
    /// nothing away.
    #[test]
    fn test_it_goes_with_the_agent_and_stays_through_a_move() {
        let tmp = tempfile::tempdir().unwrap();
        let (a, b) = two_nodes(&tmp);
        for id in ["ag_one", "ag_two"] {
            a.0.lock()
                .execute(
                    "INSERT INTO agents (id, name, harness, created_at, updated_at)
                     VALUES (?1, ?1, 'claude_code', ?2, ?2)",
                    [id, &now_utc()],
                )
                .unwrap();
            tell(&a.0, id, "Write short posts.");
        }
        a.sends(&b);
        // as a node that is out of touch still has it
        let late = b.0.export_operational(&b.1).unwrap();
        a.0.release_agent(&owner(), "ag_one").unwrap();
        a.0.delete_agent(&owner(), "ag_two").unwrap();
        a.sends(&b);
        a.0.apply_operational(&a.1, &late).unwrap();
        for node in [&a, &b] {
            assert_eq!(goes_by(&node.0, "ag_one"), ["Write short posts."]);
            assert!(goes_by(&node.0, "ag_two").is_empty());
        }
    }
}
