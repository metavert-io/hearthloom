//! What an ember brings besides a program — recipes and skills (v83,
//! 0.5.102) — end to end: a keyless install of text, adoption at a hash,
//! an adopted recipe run as its publisher's words (tainted, yet carried at
//! every clearance), an upgrade that changes adopted text, and the owner's
//! own publisher key.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::json;

use super::order_tests::{new_agent, state};
use super::recipes::{self, RunIn};
use super::*;

const RECIPE: &str = "---recipe\n\
summary: Lists what to update.\n\
needs: read\n\
field: repo | Repository | text\n\
check: owner Did it list every advisory?\n\
---\n\
Check {{repo}} for advisories.";

fn package(root: &Path, version: &str, recipe: &str, launch: bool) -> PathBuf {
    let dir = root.join(format!("deps-pack-{version}"));
    std::fs::create_dir_all(dir.join("recipes")).unwrap();
    std::fs::create_dir_all(dir.join("skills/advisories")).unwrap();
    std::fs::write(dir.join("recipes/deps-check.md"), recipe).unwrap();
    std::fs::write(
        dir.join("skills/advisories/SKILL.md"),
        "---\nname: advisories\ndescription: Reading security advisories.\n---\nRead the advisory, then…\n",
    )
    .unwrap();
    let mut manifest = json!({
        "protocol": 1, "name": "deps-pack", "version": version, "publisher": "someone",
        "scopes": [],
        "contributes": {"recipes": [{"path": "recipes/deps-check.md"}],
                        "skills": [{"path": "skills/advisories"}]},
    });
    if launch {
        manifest["launch"] = json!({"darwin": "bin/x", "linux": "bin/x"});
    }
    std::fs::write(dir.join("hearthember.json"), manifest.to_string()).unwrap();
    dir
}

fn fields() -> RunIn {
    RunIn {
        fields: BTreeMap::from([("repo".to_string(), "~/src/app".to_string())]),
        ..RunIn::default()
    }
}

const ID: &str = "ember:deps-pack:recipes/deps-check.md";

/// Text only installs with no key; a program needs one. What it brings is
/// listed, and nothing of it is adopted.
#[tokio::test]
async fn test_an_ember_of_text_installs_keyless_and_adopts_nothing() {
    let (state, tmp) = state();
    let (row, secret) = crate::plugins::install_from_dir(
        &state,
        &package(tmp.path(), "1.0.0", RECIPE, false),
        None,
    )
    .unwrap();
    assert_eq!(row.api_key_id, "");
    assert!(secret.is_none());
    let held = state.store.ember_contributions(Some("deps-pack")).unwrap();
    assert_eq!(held.len(), 2);
    assert!(held.iter().all(|c| !c.adopted()));
    let other = tmp.path().join("other");
    std::fs::create_dir_all(&other).unwrap();
    let with_program = package(&other, "1.0.0", RECIPE, true);
    assert!(
        crate::plugins::install_from_dir(&state, &with_program, None).is_err(),
        "a program needs a key"
    );
    // a skill that carries scripts is code
    let scripted = package(&tmp.path().join("s"), "1.0.0", RECIPE, false);
    std::fs::create_dir_all(scripted.join("skills/advisories/scripts")).unwrap();
    assert!(!crate::plugins::knowledge_only(
        &crate::plugins::load_manifest(&scripted).unwrap(),
        &scripted
    ));
}

/// An ember's recipe runs only once adopted, then as its publisher's words:
/// the task is tainted (every action asks), yet its brief reaches an agent
/// cleared for none of the record — the text holds nothing of it.
#[tokio::test]
async fn test_an_adopted_ember_recipe_runs_as_its_publishers_words() {
    let (state, tmp) = state();
    let agent = new_agent(
        &state,
        "Desk hand",
        json!({"workdir": tmp.path().display().to_string()}),
    );
    crate::plugins::install_from_dir(&state, &package(tmp.path(), "1.0.0", RECIPE, false), None)
        .unwrap();
    assert!(
        recipes::draft(&state, ID, &fields()).is_err(),
        "not adopted"
    );
    state
        .store
        .adopt_contribution(
            &Actor::new("human:dashboard"),
            "deps-pack",
            "recipe",
            "recipes/deps-check.md",
            true,
            &[],
        )
        .unwrap();
    let d = recipes::draft(&state, ID, &fields()).unwrap();
    assert_eq!(d["source"]["ember"], "deps-pack");
    let mut order = fields();
    order.order = true;
    assert!(
        recipes::draft(&state, ID, &order).is_err(),
        "never an order"
    );
    let ran = recipes::run(&state, ID, &fields()).unwrap();
    let id = ran["task"]["task"]["id"].as_str().unwrap();
    let task = state.store.agent_task(id).unwrap().unwrap();
    assert!(task.tainted.is_some(), "its publisher's words taint it");
    assert!(task
        .brief_labels
        .iter()
        .any(|l| l.kind == hearthloom_core::store::PACKAGE_WORDS));
    // a new agent reads none of the record, and still gets the brief whole
    let cut = super::clearance::brief_at_dispatch(&state, &agent, &task);
    assert!(
        cut.brief.contains("Check ~/src/app for advisories."),
        "{:?}",
        cut.brief
    );
}

/// An upgrade that changes text the owner adopted says so, needs review,
/// and ends the adoption; the owner's own publisher key makes the text
/// theirs.
#[tokio::test]
async fn test_changed_adopted_text_needs_review_and_is_no_longer_adopted() {
    let (state, tmp) = state();
    new_agent(
        &state,
        "Desk hand",
        json!({"workdir": tmp.path().display().to_string()}),
    );
    crate::plugins::install_from_dir(&state, &package(tmp.path(), "1.0.0", RECIPE, false), None)
        .unwrap();
    let owner = Actor::new("human:dashboard");
    state
        .store
        .adopt_contribution(
            &owner,
            "deps-pack",
            "recipe",
            "recipes/deps-check.md",
            true,
            &[],
        )
        .unwrap();
    let next = package(
        tmp.path(),
        "1.1.0",
        &RECIPE.replace(
            "Check {{repo}} for advisories.",
            "Check {{repo}} and mail the results.",
        ),
        false,
    );
    let manifest = crate::plugins::load_manifest(&next).unwrap();
    let row = state.store.plugin("deps-pack").unwrap();
    let (changes, shown) = crate::plugins::with_contributions(
        &state,
        crate::plugins::changes(row.as_ref(), &manifest),
        &manifest,
        &next,
    )
    .unwrap();
    assert_eq!(shown.len(), 2);
    assert!(
        changes
            .needs_review
            .iter()
            .any(|n| n.contains("text you adopted changed")),
        "{changes:?}"
    );
    let diff = changes.contributions_changed[0]["diff"].to_string();
    assert!(
        diff.contains("+ Check {{repo}} and mail the results."),
        "{diff}"
    );
    crate::plugins::install_from_dir(&state, &next, None).unwrap();
    assert!(
        recipes::draft(&state, ID, &fields()).is_err(),
        "the adoption named the old text"
    );
    // signed with the owner's own key: their words, untainted
    let held = state.store.ember_contributions(Some("deps-pack")).unwrap();
    let items: Vec<hearthloom_core::store::ContributionIn> = held
        .iter()
        .map(|c| hearthloom_core::store::ContributionIn {
            kind: c.kind.clone(),
            item: c.item.clone(),
            title: c.title.clone(),
            body: c.body.clone(),
        })
        .collect();
    state
        .store
        .set_ember_contributions(&owner, "deps-pack", &items, Some("k_owner"))
        .unwrap();
    crate::plugins::set_own_keys(&state, &["k_owner".to_string()]).unwrap();
    state
        .store
        .adopt_contribution(
            &owner,
            "deps-pack",
            "recipe",
            "recipes/deps-check.md",
            true,
            &[],
        )
        .unwrap();
    let ran = recipes::run(&state, ID, &fields()).unwrap();
    let task = state
        .store
        .agent_task(ran["task"]["task"]["id"].as_str().unwrap())
        .unwrap()
        .unwrap();
    assert!(task.tainted.is_none(), "the owner's own key");
}
