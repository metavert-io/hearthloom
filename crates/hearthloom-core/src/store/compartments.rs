//! Compartments: what one read may see beyond the vault. A compartment
//! names a part of the record — a life area (`area:work`), a source
//! (`source:substack`), or a Project by its NAME (`project:Launch`: entity
//! ids are minted per node, while a Project's name is what every node
//! knows it by — episodes and renames travel by name — so a clearance that
//! syncs or moves with its agent means the same Project everywhere; each
//! node resolves the name to its own ids when the filter is built) — and a
//! filter made of several admits what falls in ANY of them (a union):
//! an agent cleared for `area:work` and `source:substack` sees its work
//! memories and every Substack post, nothing else. Private is never in
//! any compartment: the vault is a separate, stricter gate.
//!
//! The filter generalises the area limit on scoped keys (`grants.areas`):
//! a bare life area (`work`) still parses as `area:work`, so an existing
//! area-limited key reads exactly as before. It lives in the store's
//! THREAD-LOCAL read scope (`ReadScope`), entered around every poll of a
//! request; work handed to another thread must enter it again there
//! (daemon `scoped.rs`).
//!
//! Enforcement is two twins kept in step (a test checks them against
//! each other): `episode_sql` / `scope_sql` narrow SQL reads, and
//! `admits` judges one content label in Rust (`clearance::flow_check`).
//! Both fail closed: an unknown or malformed label is dropped — so a
//! filter narrows, never widens — and a filter that keeps nothing admits
//! nothing. Rows that carry only a life area (entities, notes, tasks,
//! edges, beliefs) are admitted by the filter's areas alone; source and
//! Project compartments admit episodes. A later kind (a client) adds a
//! variant and its two predicates here — the enforcement points don't
//! change.

use std::cell::RefCell;
use std::sync::Arc;

use anyhow::{anyhow, Result};

use super::clearance::ContentLabel;
use super::episodes::printable_name;
use super::graph::{merge_group, resolve_merged};
use super::{Store, LIFE_AREAS};

/// The kinds of compartment this build knows.
pub const COMPARTMENT_KINDS: &[&str] = &["area", "source", "project"];

/// One part of the record a filter can admit.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Compartment {
    /// A life area (`LIFE_AREAS`; never private).
    Area(&'static str),
    /// Every episode of one source (`printable_name`, so it can sit in SQL).
    Source(String),
    /// Episodes linked to a Project entity or a repo the owner put under
    /// it, by the Project's NAME (never in SQL text: resolved to this
    /// node's entity ids, as parameters, by `Store::compartment_filter`).
    Project(String),
}

/// The longest Project name a compartment holds, in characters.
const MAX_PROJECT_NAME: usize = 200;

impl Compartment {
    /// Parse one label. A bare life area is an area (the `grants.areas`
    /// form). Anything this build can't read is None — the caller drops
    /// it, which narrows.
    pub fn parse(label: &str) -> Option<Compartment> {
        let label = label.trim();
        let (kind, value) = label.split_once(':').unwrap_or(("area", label));
        match kind {
            "area" => LIFE_AREAS
                .iter()
                .copied()
                .find(|a| *a == value)
                .map(Compartment::Area),
            "source" if printable_name(value) => Some(Compartment::Source(value.to_string())),
            "project" if project_name_shaped(value.trim()) => {
                Some(Compartment::Project(value.trim().to_string()))
            }
            _ => None,
        }
    }

    /// The canonical label (`area:work`, `source:substack`, `project:Launch`).
    pub fn label(&self) -> String {
        match self {
            Compartment::Area(a) => format!("area:{a}"),
            Compartment::Source(s) => format!("source:{s}"),
            Compartment::Project(p) => format!("project:{p}"),
        }
    }
}

/// A Project name a label can hold: one line, not empty, not too long.
fn project_name_shaped(name: &str) -> bool {
    !name.is_empty()
        && name.chars().count() <= MAX_PROJECT_NAME
        && !name.chars().any(char::is_control)
}

/// An id that can sit quoted in SQL: letters, digits, `_` and `-` only.
fn entity_id_shaped(id: &str) -> bool {
    (3..=80).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// The owner's input, checked: every label must parse (an unknown one is
/// refused here, with its name, rather than silently dropped), and there
/// must be at least one. Returns the canonical labels, sorted, once each.
pub fn check_compartments(labels: &[String]) -> Result<Vec<String>> {
    let mut out = std::collections::BTreeSet::new();
    for label in labels {
        let Some(c) = Compartment::parse(label) else {
            return Err(anyhow!(
                "unknown compartment {label:?} — use area:<{}>, source:<name> or project:<Project name>",
                LIFE_AREAS.join("|")
            ));
        };
        out.insert(c.label());
    }
    if out.is_empty() {
        return Err(anyhow!("name at least one compartment"));
    }
    Ok(out.into_iter().collect())
}

/// A resolved filter: what one read may see. Made by
/// `Store::compartment_filter` (Projects need the graph) or, for areas
/// alone, `CompartmentFilter::areas_only`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CompartmentFilter {
    areas: Vec<&'static str>,
    sources: Vec<String>,
    /// The entities a Project compartment admits episodes through: each
    /// project's merge group and the repos (Projects) the OWNER put under
    /// it (`owner_attached`), with theirs.
    project_entities: Vec<String>,
    /// The compartments it was made from, canonical.
    labels: Vec<String>,
    /// AN AGENT'S OWN REPORTS (the agent's id): every compartment an
    /// agent is cleared for holds the reports it wrote — source `agent`,
    /// their recorded origin naming one of its tasks (only the daemon
    /// records one) — never private. A report's source is always `agent`,
    /// so without this an agent cleared for sources alone (`source:git`)
    /// could never read its own reports back, nor be told what its failing
    /// procedure printed. Never a nameable compartment: set only for the
    /// agent the clearance is (`Store::resolve_clearance`). Only reports of
    /// runs STARTED UNDER the clearance as it is now (the agent's id, then
    /// that clearance's identity — its stamp and a hash of its value,
    /// `clearance::clearance_identity` — which each run records when it
    /// starts, `agent_tasks.clearance_at`; a run under a later stamp counts
    /// too): a report holds what its run could read then, so one written
    /// under a wider clearance stays out once the owner narrows it — also
    /// one a node that hadn't heard of the narrowing started after it, and
    /// one written under another clearance of the same stamp (two nodes
    /// that changed it in the same second) — and is admitted only as any
    /// other memory is (its area, its Projects).
    own_reports: Option<(String, String)>,
    /// A second filter content must ALSO pass (`and`): the intersection
    /// of two limits — a key's own and its agent's clearance.
    also: Option<Box<CompartmentFilter>>,
}

impl CompartmentFilter {
    /// A filter of life areas only (unknown labels dropped) — what an
    /// area-limited key's `grants.areas` makes.
    pub fn areas_only(areas: &[String]) -> Self {
        let parsed: Vec<Compartment> = areas
            .iter()
            .filter_map(|a| match Compartment::parse(a) {
                Some(Compartment::Area(x)) => Some(Compartment::Area(x)),
                _ => None,
            })
            .collect();
        Self::from_parsed(&parsed, Vec::new())
    }

    fn from_parsed(parsed: &[Compartment], project_entities: Vec<String>) -> Self {
        let mut f = CompartmentFilter::default();
        for c in parsed {
            match c {
                Compartment::Area(a) if !f.areas.contains(a) => f.areas.push(a),
                Compartment::Source(s) if !f.sources.contains(s) => f.sources.push(s.clone()),
                _ => {}
            }
            let label = c.label();
            if !f.labels.contains(&label) {
                f.labels.push(label);
            }
        }
        // areas in LIFE_AREAS order: the SQL an area-limited key gets stays
        // what it always was
        f.areas
            .sort_by_key(|a| LIFE_AREAS.iter().position(|x| x == a));
        f.project_entities = project_entities
            .into_iter()
            .filter(|id| entity_id_shaped(id))
            .collect();
        f.project_entities.sort();
        f.project_entities.dedup();
        f
    }

    /// The compartments it was made from.
    pub fn labels(&self) -> &[String] {
        &self.labels
    }

    /// The compartments this filter AND every filter joined to it (`and`)
    /// name — what a reader of their intersection is cleared for BY NAME
    /// (an agent's words, `written_within`; a board's one compartment,
    /// `board_check`). Narrow: two filters that meet only in what they
    /// admit (an area and a Project in it) name none in common.
    pub fn common_labels(&self) -> Vec<String> {
        let mut out = self.labels.clone();
        if let Some(also) = &self.also {
            let theirs = also.common_labels();
            out.retain(|l| theirs.contains(l));
        }
        out
    }

    /// The same filter, also admitting this agent's own reports of runs
    /// started under the clearance `since` names (`clearance_identity`) or
    /// under one stamped later. An id or an identity of another shape — an
    /// empty one too — admits none: both sit quoted in SQL.
    pub fn with_own_reports(mut self, agent_id: &str, since: &str) -> Self {
        let stamp_shaped = !since.is_empty()
            && since.len() <= 64
            && since.chars().all(|c| {
                c.is_ascii_digit()
                    || matches!(c, '-' | ':' | 'T' | 'Z' | '.' | '+' | '#' | 'a'..='f')
            });
        self.own_reports = (super::clearance::agent_id_shaped(agent_id) && stamp_shaped)
            .then(|| (agent_id.to_string(), since.to_string()));
        self
    }

    /// What both filters admit (their intersection) — each twin applies
    /// both, so the SQL and `admits` stay in step.
    pub fn and(mut self, other: CompartmentFilter) -> CompartmentFilter {
        self.also = Some(Box::new(match self.also.take() {
            Some(previous) => previous.and(other),
            None => other,
        }));
        self
    }

    /// Does it admit nothing at all? (An agent's own reports don't count:
    /// a clearance whose compartments hold nothing here admits nothing.)
    pub fn admits_nothing(&self) -> bool {
        self.admits_nothing_here() || self.also.as_ref().is_some_and(|f| f.admits_nothing())
    }

    fn admits_nothing_here(&self) -> bool {
        self.areas.is_empty() && self.sources.is_empty() && self.project_entities.is_empty()
    }

    /// SQL tail for a row that carries only a life area (an entity, a note,
    /// a task, an edge, a belief): its areas, or nothing.
    pub(crate) fn scope_sql(&self, column: &str) -> String {
        let mut sql = if self.areas.is_empty() {
            " AND 0".into()
        } else {
            format!(" AND {column} IN ({})", quoted(&self.areas))
        };
        if let Some(also) = &self.also {
            sql.push_str(&also.scope_sql(column));
        }
        sql
    }

    /// SQL tail for an episode row aliased `alias` ("" when the statement
    /// reads `episodes` alone): its area, its source, or a link to an
    /// admitted Project. Private is excluded on every branch.
    pub(crate) fn episode_sql(&self, alias: &str) -> String {
        let p = if alias.is_empty() {
            String::new()
        } else {
            format!("{alias}.")
        };
        let mut branches = Vec::new();
        if !self.areas.is_empty() {
            branches.push(format!("{p}scope IN ({})", quoted(&self.areas)));
        }
        if !self.sources.is_empty() {
            branches.push(format!(
                "({p}source IN ({}) AND {p}scope != 'private')",
                quoted(&self.sources)
            ));
        }
        if !self.project_entities.is_empty() {
            // the caller's statement keeps `superseded_by IS NULL` on the
            // episode row itself; this only names which rows are linked
            branches.push(format!(
                "({p}id IN (SELECT episode_id FROM episode_entities /* all-episodes: a link test, the outer row carries supersession */ \
                 WHERE entity_id IN ({})) AND {p}scope != 'private')",
                quoted(&self.project_entities)
            ));
        }
        if let Some((agent, since)) = &self.own_reports {
            // only with a compartment of its own: a filter that admits
            // nothing else admits nothing (`admits_nothing`); and only runs
            // started under the clearance as it is now
            if !branches.is_empty() {
                let later = stamped_later(since);
                branches.push(format!(
                    "({p}source = 'agent' AND {p}scope != 'private' AND {p}id IN (\
                     SELECT o.episode_id FROM episode_origin o JOIN agent_tasks t ON t.id = o.task \
                     WHERE t.agent_id = '{agent}' \
                     AND (t.clearance_at = '{since}' OR t.clearance_at > '{later}')))"
                ));
            }
        }
        let mut sql = match branches.len() {
            0 => " AND 0".into(),
            // an area-only filter reads exactly as the area limit always did
            1 if self.sources.is_empty() && self.project_entities.is_empty() => {
                format!(" AND {}", branches[0])
            }
            _ => format!(" AND ({})", branches.join(" OR ")),
        };
        if let Some(also) = &self.also {
            sql.push_str(&also.episode_sql(alias));
        }
        sql
    }

    /// Is a row of this life area admitted (rows that carry only an area)?
    pub fn admits_area(&self, scope: &str) -> bool {
        scope != "private"
            && self.areas.contains(&scope)
            && self.also.as_ref().is_none_or(|f| f.admits_area(scope))
    }

    /// THE RUST TWIN of `episode_sql`: does this filter admit content with
    /// this label? Fails closed: private, or an area this label doesn't
    /// know, never passes; a source or Project admits only what its label
    /// says it is.
    pub fn admits(&self, label: &ContentLabel) -> bool {
        let Some(area) = label.area.as_deref() else {
            return false;
        };
        if area == "private" {
            return false;
        }
        let own_report = || {
            !self.admits_nothing_here()
                && label.kind == "episode"
                && label.source.as_deref() == Some("agent")
                && self.own_reports.as_ref().is_some_and(|(agent, since)| {
                    label.report_of.as_deref() == Some(agent.as_str())
                        && label.report_clearance_at.as_deref().is_some_and(|under| {
                            under == since.as_str() || under > stamped_later(since).as_str()
                        })
                })
        };
        let here = self.areas.contains(&area)
            || label
                .source
                .as_ref()
                .is_some_and(|s| self.sources.contains(s))
            || label
                .projects
                .iter()
                .any(|p| self.project_entities.contains(p))
            || own_report();
        here && self.also.as_ref().is_none_or(|f| f.admits(label))
    }
}

/// What a run's clearance identity is greater than exactly when its stamp
/// is later than the one `since` names: that stamp, then `#~` (above every
/// digest, which is hex).
fn stamped_later(since: &str) -> String {
    format!("{}#~", since.split('#').next().unwrap_or(""))
}

fn quoted<S: AsRef<str>>(items: &[S]) -> String {
    items
        .iter()
        .map(|s| format!("'{}'", s.as_ref()))
        .collect::<Vec<_>>()
        .join(",")
}

/// Did the owner put `child` under `project`? Each is given as its whole
/// merge group (`merge_group` of its winner): an attach or detach is
/// recorded under the ids it resolved to WHEN it was made, and a merge
/// since doesn't rewrite it, so the owner's word about the pair may sit
/// under any member of either group. True when the latest attach or detach
/// recorded for any such pair (`projects.rs`, in the mutations log) is an
/// attach by a person (`human:` — the HTTP route records any other key
/// under its own actor, `write_actor`). A `contains` edge an import
/// asserted — any writer with ingest can — has no such record and widens
/// no Project compartment; nor does one asserted again after the owner
/// detached it. An attach recorded before v74 (key `project_attach:
/// <project>:<child>`, no stamp) counts for nothing: the route then wrote
/// the actor the request named, so any key with `write` could have
/// recorded it as `human:…`. The owner attaches again to count it.
pub(crate) fn owner_attached(
    conn: &rusqlite::Connection,
    project_group: &[String],
    child_group: &[String],
) -> Result<bool> {
    use rusqlite::OptionalExtension;
    let mut latest: Option<(i64, String, String)> = None;
    for project in project_group {
        for child in child_group {
            let attach = format!("project_attach:{project}:{child}");
            let detach = format!("project_detach:{project}:{child}");
            // the keys are `<kind>:<project>:<child>:<stamp>:<nonce>` (a
            // detach recorded before v74: `<kind>:<project>:<child>:<stamp>`)
            // — ranges on the unique index; the latest by sequence wins. The
            // range starts past the bare `<attach>` key, so an attach from
            // before v74 is never read.
            let word: Option<(i64, String, String)> = conn
                .query_row(
                    "SELECT seq, kind, actor FROM (
                         SELECT seq, kind, actor FROM mutations
                             WHERE idempotency_key >= ?1 AND idempotency_key < ?2
                         UNION ALL
                         SELECT seq, kind, actor FROM mutations
                             WHERE idempotency_key >= ?3 AND idempotency_key < ?4
                     ) ORDER BY seq DESC LIMIT 1",
                    rusqlite::params![
                        format!("{attach}:"),
                        format!("{attach};"),
                        format!("{detach}:"),
                        format!("{detach};"),
                    ],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            if let Some(word) = word {
                if latest.as_ref().is_none_or(|l| word.0 > l.0) {
                    latest = Some(word);
                }
            }
        }
    }
    Ok(matches!(latest, Some((_, kind, actor))
        if kind == "project_attach" && actor.starts_with("human:")))
}

thread_local! {
    /// The compartments the read running on THIS thread may see (None = no
    /// limit). Set only through `enter_compartments` / `ReadScope::enter`.
    static COMPARTMENTS: RefCell<Option<Arc<CompartmentFilter>>> = const { RefCell::new(None) };
}

/// Restores the previous compartment filter when dropped.
pub struct CompartmentGuard {
    previous: Option<Option<Arc<CompartmentFilter>>>,
}

impl Drop for CompartmentGuard {
    fn drop(&mut self) {
        if let Some(previous) = self.previous.take() {
            COMPARTMENTS.with(|f| *f.borrow_mut() = previous);
        }
    }
}

/// Limit every guarded read on this thread to `filter` until the guard
/// drops. Per-THREAD: work handed to another thread enters it again there.
pub fn enter_compartments(filter: CompartmentFilter) -> CompartmentGuard {
    let previous = COMPARTMENTS.with(|f| f.borrow_mut().replace(Arc::new(filter)));
    CompartmentGuard {
        previous: Some(previous),
    }
}

/// Limit every guarded read on this thread to `areas` until the guard
/// drops — an area-limited key's filter. An unknown label is dropped,
/// never passed through, so a malformed list narrows (to nothing, at
/// worst) and no caller string ever reaches SQL.
pub fn enter_area_filter(areas: &[String]) -> CompartmentGuard {
    enter_compartments(CompartmentFilter::areas_only(areas))
}

/// The filter in force on this thread.
pub(crate) fn current_compartments() -> Option<Arc<CompartmentFilter>> {
    COMPARTMENTS.with(|f| f.borrow().clone())
}

/// Swap the thread's filter (ReadScope's enter/restore).
pub(crate) fn swap_compartments(
    next: Option<Arc<CompartmentFilter>>,
) -> Option<Arc<CompartmentFilter>> {
    COMPARTMENTS.with(|f| std::mem::replace(&mut *f.borrow_mut(), next))
}

impl Store {
    /// Resolve compartment labels into a filter. Unknown labels are
    /// dropped (narrowing). A Project is found by its name — every Project
    /// entity here of exactly that name, merged since or not, stands for
    /// its merge group's winner — and one this node holds under no such
    /// name admits nothing through it (fail closed). Only the owner renames
    /// a Project (the rename route), so no other writer can move a name to
    /// another Project. A repo the owner put under it counts on the node
    /// where it was put: the attach and its `contains` edge don't sync
    /// (store/sync.rs), so elsewhere the owner names the repo as well. Read
    /// with no filter in force: resolving which entities make up a Project
    /// is not itself a read of the record.
    pub fn compartment_filter(&self, labels: &[String]) -> Result<CompartmentFilter> {
        let parsed: Vec<Compartment> = labels
            .iter()
            .filter_map(|l| Compartment::parse(l))
            .collect();
        let mut entities = Vec::new();
        let projects: Vec<&String> = parsed
            .iter()
            .filter_map(|c| match c {
                Compartment::Project(name) => Some(name),
                _ => None,
            })
            .collect();
        if !projects.is_empty() {
            let conn = self.lock();
            let mut winners = std::collections::BTreeSet::new();
            for name in projects {
                let named: Vec<String> = {
                    let mut stmt = conn
                        .prepare("SELECT id FROM entities WHERE type = 'Project' AND name = ?1")?;
                    let rows = stmt.query_map([name], |r| r.get::<_, String>(0))?;
                    rows.collect::<std::result::Result<_, _>>()?
                };
                for id in named {
                    winners.insert(resolve_merged(&conn, &id)?);
                }
            }
            for winner in winners {
                // the Project as one identity: every entity merged into it,
                // whose edges and recorded attaches still name the member
                let group = merge_group(&conn, &winner)?;
                let contained: Vec<String> = {
                    let mut stmt = conn.prepare(&format!(
                        "SELECT DISTINCT en.id FROM edges ed
                         JOIN entities en ON en.id = ed.dst
                         WHERE ed.src IN ({}) AND ed.relation = 'contains'
                           AND ed.t_expired IS NULL AND en.type = 'Project'",
                        vec!["?"; group.len()].join(",")
                    ))?;
                    let rows = stmt.query_map(rusqlite::params_from_iter(group.iter()), |r| {
                        r.get::<_, String>(0)
                    })?;
                    rows.collect::<std::result::Result<_, _>>()?
                };
                // only what the OWNER put under the Project widens it: any
                // writer's import can assert a `contains` edge
                let mut children = std::collections::BTreeSet::new();
                for child in contained {
                    children.insert(resolve_merged(&conn, &child)?);
                }
                for child in children {
                    if child == winner {
                        continue;
                    }
                    let child_group = merge_group(&conn, &child)?;
                    if owner_attached(&conn, &group, &child_group)? {
                        entities.extend(child_group);
                    }
                }
                entities.extend(group);
            }
        }
        Ok(CompartmentFilter::from_parsed(&parsed, entities))
    }

    /// The episode tail every episode read under a compartment filter
    /// needs: the vault (as `scope_guard`) and, under a filter, its
    /// areas, sources and Projects — less the saved copies of the kinds the
    /// owner turned off for this reader (`SavedHidden`). `alias` is the
    /// episodes table's alias ("" when the statement reads `episodes` alone).
    pub(crate) fn episode_guard(&self, alias: &str) -> String {
        let p = if alias.is_empty() {
            String::new()
        } else {
            format!("{alias}.")
        };
        let mut clause = if self.private_visible() {
            String::new()
        } else {
            format!(" AND {p}scope != 'private'")
        };
        if let Some(filter) = current_compartments() {
            clause.push_str(&filter.episode_sql(alias));
        }
        clause.push_str(&super::saved_hidden_sql(alias));
        clause
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_labels_parse_narrowly() {
        assert_eq!(Compartment::parse("work"), Some(Compartment::Area("work")));
        assert_eq!(
            Compartment::parse("area:health"),
            Some(Compartment::Area("health"))
        );
        assert_eq!(
            Compartment::parse("source:substack"),
            Some(Compartment::Source("substack".into()))
        );
        // a Project by its name, which never reaches SQL text
        assert_eq!(
            Compartment::parse("project: Launch Plan "),
            Some(Compartment::Project("Launch Plan".into()))
        );
        assert_eq!(
            Compartment::parse("project:the 'big' -- plan").map(|c| c.label()),
            Some("project:the 'big' -- plan".into())
        );
        for bad in [
            "private",
            "area:private",
            "source:x' OR 1=1 --",
            "source:Upper",
            "project:",
            "project:two\nlines",
            "client:client-a",
            "",
            "area:",
        ] {
            assert_eq!(Compartment::parse(bad), None, "{bad}");
        }
        assert!(check_compartments(&["source:substack".into(), "work".into()]).is_ok());
        assert_eq!(
            check_compartments(&["work".into(), "area:work".into()]).unwrap(),
            vec!["area:work"]
        );
        assert!(check_compartments(&[]).is_err());
        assert!(check_compartments(&["private".into()]).is_err());
    }

    #[test]
    fn test_area_only_sql_is_the_area_limit() {
        let f = CompartmentFilter::areas_only(&["health".into(), "work".into(), "bogus".into()]);
        assert_eq!(f.scope_sql("e.scope"), " AND e.scope IN ('work','health')");
        assert_eq!(f.episode_sql("e"), " AND e.scope IN ('work','health')");
        let none = CompartmentFilter::areas_only(&["private".into()]);
        assert!(none.admits_nothing());
        assert_eq!(none.episode_sql("e"), " AND 0");
        assert_eq!(none.scope_sql("scope"), " AND 0");
    }

    #[test]
    fn test_sql_and_admits_agree() {
        let f = CompartmentFilter::from_parsed(
            &[
                Compartment::Area("work"),
                Compartment::Source("substack".into()),
            ],
            vec!["en_p1".into()],
        );
        let label = |area: &str, source: &str, projects: &[&str]| ContentLabel {
            kind: "episode".into(),
            area: Some(area.into()),
            source: Some(source.into()),
            projects: projects.iter().map(|p| p.to_string()).collect(),
            ..Default::default()
        };
        assert!(f.admits(&label("work", "git", &[])));
        assert!(f.admits(&label("personal", "substack", &[])));
        assert!(f.admits(&label("family", "notes", &["en_p1"])));
        assert!(!f.admits(&label("family", "notes", &["en_p2"])));
        assert!(!f.admits(&label("private", "substack", &["en_p1"])));
        let unknown = ContentLabel {
            area: None,
            source: Some("substack".into()),
            ..Default::default()
        };
        assert!(!f.admits(&unknown), "an unknown area never passes");
        // rows with only an area: the filter's areas alone
        assert!(f.admits_area("work") && !f.admits_area("personal"));
        let source_only =
            CompartmentFilter::from_parsed(&[Compartment::Source("x".into())], vec![]);
        assert_eq!(source_only.scope_sql("scope"), " AND 0");
    }

    /// AN AGENT'S OWN REPORTS ARE IN ITS COMPARTMENT, the two twins alike:
    /// an agent cleared for a source alone reads the reports its own tasks
    /// wrote (source `agent`) — not another agent's, nor an `agent` memory
    /// no task of it recorded, nor one in the vault — and a clearance that
    /// holds nothing here still admits nothing.
    #[test]
    fn test_an_agents_own_reports_are_in_its_compartment() {
        use crate::ingest::{EpisodeDraft, IngestBatch};
        use crate::time::{EventTime, TimeUncertainty};
        let tmp = tempfile::tempdir().unwrap();
        let home = crate::paths::Home::at(tmp.path());
        home.init().unwrap();
        let store = Store::open(&home.db_path()).unwrap();
        let actor = super::super::Actor::new("human:test");
        const BEFORE: &str = "2026-01-01T00:00:00Z";
        const GIT: &str = r#"{"memory":"compartments","compartments":["source:git"]}"#;
        let since = super::super::clearance::clearance_identity(GIT, BEFORE);
        let task_of = |agent: &str| {
            store
                .agent_clearance_adopt(&actor, agent, GIT, BEFORE)
                .unwrap();
            let id = store
                .create_agent_task(&actor, None, Some(agent), "r", "b", &[], None, false)
                .unwrap()
                .id;
            // a run that started (under the clearance stamped BEFORE, which
            // it records)
            store
                .set_agent_task_status(&actor, &id, "running", None, None, None)
                .unwrap();
            id
        };
        let (mine, theirs) = (task_of("ag_mine"), task_of("ag_theirs"));
        let land = |source: &str, source_ref: &str, scope: &str, task: Option<&str>| {
            store
                .apply_batch(
                    &home,
                    &IngestBatch {
                        actor: "agent:Writer".into(),
                        session_id: None,
                        episodes: vec![EpisodeDraft {
                            source: source.into(),
                            source_ref: source_ref.into(),
                            kind: "agent_task".into(),
                            title: source_ref.into(),
                            body: "words".into(),
                            event_time: EventTime::parse_rfc3339(
                                "2026-11-15T07:30:00Z",
                                TimeUncertainty::Exact,
                            )
                            .unwrap(),
                            trust: "agent".into(),
                            scope: Some(scope.into()),
                            entities: vec![],
                            edges: vec![],
                        }],
                    },
                )
                .unwrap();
            let id = crate::ids::episode_id(source, source_ref);
            if let Some(task) = task {
                store.set_origin_task(&id, task).unwrap();
            }
            id
        };
        let own = land("agent", &format!("task:{mine}"), "personal", Some(&mine));
        let other = land(
            "agent",
            &format!("task:{theirs}"),
            "personal",
            Some(&theirs),
        );
        let untasked = land("agent", "task:none", "personal", None);
        let vaulted = land("agent", "task:vault", "private", Some(&mine));
        let git = land("git", "commit:1", "work", None);
        let filter = store
            .compartment_filter(&["source:git".into()])
            .unwrap()
            .with_own_reports("ag_mine", &since);
        let ids = [&own, &other, &untasked, &vaulted, &git];
        let by_sql: Vec<String> = {
            let conn = store.lock();
            let mut stmt = conn
                .prepare(&format!(
                    "SELECT id FROM episodes WHERE superseded_by IS NULL{} ORDER BY id",
                    filter.episode_sql("")
                ))
                .unwrap();
            let rows = stmt.query_map([], |r| r.get::<_, String>(0)).unwrap();
            rows.map(|r| r.unwrap()).collect()
        };
        let labels = store
            .episode_labels(&ids.iter().map(|s| s.to_string()).collect::<Vec<_>>())
            .unwrap();
        let mut by_label: Vec<String> = labels
            .iter()
            .filter(|l| filter.admits(l))
            .filter_map(|l| l.id.clone())
            .collect();
        by_label.sort();
        let mut expected = vec![own.clone(), git.clone()];
        expected.sort();
        assert_eq!(by_label, expected, "admits");
        assert_eq!(by_sql, expected, "the SQL twin");
        // without its own reports (another agent's filter), only git
        let theirs_filter = store
            .compartment_filter(&["source:git".into()])
            .unwrap()
            .with_own_reports("ag_theirs", &since);
        assert!(!theirs_filter.admits(labels.iter().find(|l| l.id.as_ref() == Some(&own)).unwrap()));
        // a clearance that holds nothing here admits nothing, its reports
        // included
        let empty = store
            .compartment_filter(&["project:Nowhere".into()])
            .unwrap()
            .with_own_reports("ag_mine", &since);
        assert!(empty.admits_nothing());
        assert_eq!(empty.episode_sql(""), " AND 0");
        assert!(!empty.admits(labels.iter().find(|l| l.id.as_ref() == Some(&own)).unwrap()));
    }

    /// A NARROWED CLEARANCE DOESN'T KEEP ITS OLD REPORTS: an agent cleared
    /// for health files its report there; once the owner narrows it to work,
    /// the report is no longer its compartment's — neither twin admits it —
    /// while a report of a run started under the clearance as it is now
    /// still is. A run counts by the clearance it started under, never by
    /// when it started: a narrowing stamped before the run, which reached
    /// this node only after it, keeps its report out too.
    #[test]
    fn test_own_reports_from_before_a_narrowing_stay_out() {
        use crate::ingest::{EpisodeDraft, IngestBatch};
        use crate::time::{EventTime, TimeUncertainty};
        let tmp = tempfile::tempdir().unwrap();
        let home = crate::paths::Home::at(tmp.path());
        home.init().unwrap();
        let store = Store::open(&home.db_path()).unwrap();
        let actor = super::super::Actor::new("human:test");
        const WIDE: &str = "2026-01-01T00:00:00Z";
        // narrowed elsewhere at a time before the run below starts, but
        // heard of here only after it
        const NARROWED: &str = "2026-06-01T00:00:00Z";
        const HEALTH: &str = r#"{"memory":"compartments","compartments":["area:health"]}"#;
        const WORK: &str = r#"{"memory":"compartments","compartments":["area:work"]}"#;
        use super::super::clearance::clearance_identity as identity;
        store
            .agent_clearance_adopt(&actor, "ag_mine", HEALTH, WIDE)
            .unwrap();
        let report_of = |agent: &str, n: &str, scope: &str| {
            let task = store
                .create_agent_task(&actor, None, Some(agent), "r", "b", &[], None, false)
                .unwrap()
                .id;
            store
                .set_agent_task_status(&actor, &task, "running", None, None, None)
                .unwrap();
            store
                .apply_batch(
                    &home,
                    &IngestBatch {
                        actor: "agent:Writer".into(),
                        session_id: None,
                        episodes: vec![EpisodeDraft {
                            source: "agent".into(),
                            source_ref: format!("task:{n}"),
                            kind: "agent_task".into(),
                            title: n.into(),
                            body: "what the run read".into(),
                            event_time: EventTime::parse_rfc3339(
                                "2026-11-15T07:30:00Z",
                                TimeUncertainty::Exact,
                            )
                            .unwrap(),
                            trust: "agent".into(),
                            scope: Some(scope.into()),
                            entities: vec![],
                            edges: vec![],
                        }],
                    },
                )
                .unwrap();
            let id = crate::ids::episode_id("agent", &format!("task:{n}"));
            store.set_origin_task(&id, &task).unwrap();
            id
        };
        let report = |n: &str, scope: &str| report_of("ag_mine", n, scope);
        let health = report("health-run", "health");
        let label = |id: &str| store.episode_labels(&[id.to_string()]).unwrap().remove(0);
        let sql_admits = |filter: &CompartmentFilter, id: &str| {
            let conn = store.lock();
            conn.query_row(
                &format!(
                    "SELECT COUNT(*) FROM episodes WHERE id = ?1 AND superseded_by IS NULL{}",
                    filter.episode_sql("")
                ),
                [id],
                |r| r.get::<_, i64>(0),
            )
            .unwrap()
                == 1
        };
        assert_eq!(
            label(&health).report_clearance_at,
            Some(identity(HEALTH, WIDE))
        );
        // under the clearance it started under, it is its compartment's,
        // whatever that clearance names
        let standing = store
            .compartment_filter(&["area:work".into()])
            .unwrap()
            .with_own_reports("ag_mine", &identity(HEALTH, WIDE));
        assert!(standing.admits(&label(&health)));
        assert!(sql_admits(&standing, &health));
        // the narrowing arrives — stamped before the run started
        assert!(store
            .agent_clearance_adopt(&actor, "ag_mine", WORK, NARROWED)
            .unwrap());
        let narrowed = store.resolve_clearance("ag_mine").unwrap().filter.unwrap();
        assert!(!narrowed.admits(&label(&health)), "admits");
        assert!(!sql_admits(&narrowed, &health), "the SQL twin");
        // a run started under the narrowed clearance: its report is
        let work = report("work-run", "work");
        assert_eq!(
            label(&work).report_clearance_at,
            Some(identity(WORK, NARROWED))
        );
        let outside_work = store
            .compartment_filter(&["source:git".into()])
            .unwrap()
            .with_own_reports("ag_mine", &identity(WORK, NARROWED));
        assert!(outside_work.admits(&label(&work)));
        assert!(sql_admits(&outside_work, &work));
        // …and so is one of a run under a clearance stamped later, which
        // hasn't reached this node yet
        let earlier = store
            .compartment_filter(&["source:git".into()])
            .unwrap()
            .with_own_reports("ag_mine", &identity(HEALTH, WIDE));
        assert!(earlier.admits(&label(&work)));
        assert!(sql_admits(&earlier, &work));
        // a clearance with no stamp holds none of its reports
        let unstamped = store
            .compartment_filter(&["area:work".into()])
            .unwrap()
            .with_own_reports("ag_mine", "");
        assert!(!unstamped.admits(&label(&health)));
        assert!(!sql_admits(&unstamped, &health));

        // ANOTHER CLEARANCE OF THE SAME STAMP: two nodes changed it in the
        // same second; this one held health and ran under it, then took the
        // other node's work clearance (the greater text wins the tie), its
        // stamp unchanged. The health report is no longer its compartment's.
        const TIED: &str = "2026-08-01T00:00:00Z";
        assert!(WORK > HEALTH, "the tie goes to work");
        store
            .agent_clearance_adopt(&actor, "ag_tied", HEALTH, TIED)
            .unwrap();
        let tied_health = report_of("ag_tied", "tied-health-run", "health");
        assert!(store
            .agent_clearance_adopt(&actor, "ag_tied", WORK, TIED)
            .unwrap());
        assert_eq!(
            store
                .agent_clearance_stored("ag_tied")
                .unwrap()
                .map(|(_, at)| at)
                .as_deref(),
            Some(TIED),
            "the stamp didn't move"
        );
        let now_work = store.resolve_clearance("ag_tied").unwrap().filter.unwrap();
        assert!(!now_work.admits(&label(&tied_health)), "admits");
        assert!(!sql_admits(&now_work, &tied_health), "the SQL twin");
        // a run under the work clearance of that stamp: its report is
        let tied_work = report_of("ag_tied", "tied-work-run", "work");
        assert!(now_work.admits(&label(&tied_work)));
        assert!(sql_admits(&now_work, &tied_work));

        // THE SAME CLEARANCE WRITTEN ANOTHER WAY under that stamp is the
        // same clearance: the identity is its value's, not its text's. A
        // node that held one text ran under it, then took the other (the
        // greater text wins the tie): its report is still its compartment's.
        const WORK_AGAIN: &str = r#"{"compartments":["area:work"],"memory":"compartments"}"#;
        assert!(WORK > WORK_AGAIN, "the tie goes to the other text");
        assert_eq!(identity(WORK, TIED), identity(WORK_AGAIN, TIED));
        assert_ne!(identity(HEALTH, TIED), identity(WORK, TIED));
        store
            .agent_clearance_adopt(&actor, "ag_same", WORK_AGAIN, TIED)
            .unwrap();
        let same_work = report_of("ag_same", "same-work-run", "work");
        assert!(store
            .agent_clearance_adopt(&actor, "ag_same", WORK, TIED)
            .unwrap());
        let same = store.resolve_clearance("ag_same").unwrap().filter.unwrap();
        let elsewhere = store
            .compartment_filter(&["source:git".into()])
            .unwrap()
            .with_own_reports(
                "ag_same",
                &identity(
                    &store.agent_clearance_stored("ag_same").unwrap().unwrap().0,
                    TIED,
                ),
            );
        assert!(same.admits(&label(&same_work)));
        assert!(sql_admits(&same, &same_work));
        assert!(elsewhere.admits(&label(&same_work)), "by its value");
        // a text that isn't a clearance names none: no report of it counts
        assert_eq!(identity("not a clearance", TIED), "");
    }
}
