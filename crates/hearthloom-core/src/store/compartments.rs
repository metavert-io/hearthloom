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

    /// What both filters admit (their intersection) — each twin applies
    /// both, so the SQL and `admits` stay in step.
    pub fn and(mut self, other: CompartmentFilter) -> CompartmentFilter {
        self.also = Some(Box::new(match self.also.take() {
            Some(previous) => previous.and(other),
            None => other,
        }));
        self
    }

    /// Does it admit nothing at all?
    pub fn admits_nothing(&self) -> bool {
        (self.areas.is_empty() && self.sources.is_empty() && self.project_entities.is_empty())
            || self.also.as_ref().is_some_and(|f| f.admits_nothing())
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
        let here = self.areas.contains(&area)
            || label
                .source
                .as_ref()
                .is_some_and(|s| self.sources.contains(s))
            || label
                .projects
                .iter()
                .any(|p| self.project_entities.contains(p));
        here && self.also.as_ref().is_none_or(|f| f.admits(label))
    }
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
    /// areas, sources and Projects. `alias` is the episodes table's alias
    /// ("" when the statement reads `episodes` alone).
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
}
