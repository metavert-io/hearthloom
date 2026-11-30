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

/// The digest of the recipe's text as the node holds it now (what the
/// owner is shown, and adopts at).
fn read(state: &AppState) -> String {
    state
        .store
        .ember_contributions(Some("deps-pack"))
        .unwrap()
        .into_iter()
        .find(|c| c.kind == "recipe")
        .unwrap()
        .digest
}

/// A test publisher key: its public key (base64) and its fingerprint.
fn test_key() -> (ed25519_dalek::SigningKey, String, String) {
    use base64::Engine;
    let sk = ed25519_dalek::SigningKey::from_bytes(&[7u8; 32]);
    let public = base64::engine::general_purpose::STANDARD.encode(sk.verifying_key().to_bytes());
    let fingerprint = crate::registry_client::key_fingerprint(&public).unwrap();
    (sk, public, fingerprint)
}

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
            &read(&state),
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
            &read(&state),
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
    let (_, own_public, own_fp) = test_key();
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
        .set_ember_contributions(&owner, "deps-pack", &items, Some(&own_fp))
        .unwrap();
    // named by its public key, kept by its fingerprint
    crate::plugins::set_own_keys(&state, &[own_public]).unwrap();
    assert_eq!(crate::plugins::own_keys(&state), vec![own_fp.clone()]);
    assert!(
        crate::plugins::set_own_keys(&state, &["k_owner".to_string()]).is_err(),
        "a key id is no key"
    );
    state
        .store
        .adopt_contribution(
            &owner,
            "deps-pack",
            "recipe",
            "recipes/deps-check.md",
            true,
            &read(&state),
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

/// A contributed path is a path inside the package, reached through the
/// package's own folders: a leading `/`, or a link, leads nowhere.
#[tokio::test]
async fn test_what_an_ember_brings_stays_inside_its_package() {
    let (_state, tmp) = state();
    let dir = package(tmp.path(), "1.0.0", RECIPE, false);
    let manifest_at = dir.join("hearthember.json");
    let mut manifest: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&manifest_at).unwrap()).unwrap();
    manifest["contributes"]["recipes"][0]["path"] = json!("/etc/hosts");
    std::fs::write(&manifest_at, manifest.to_string()).unwrap();
    assert!(crate::plugins::load_manifest(&dir).is_err(), "a leading /");
    // a folder that is a link out of the package
    let outside = tmp.path().join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("deps-check.md"), RECIPE).unwrap();
    manifest["contributes"]["recipes"][0]["path"] = json!("linked/deps-check.md");
    std::fs::write(&manifest_at, manifest.to_string()).unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside, dir.join("linked")).unwrap();
        let m = crate::plugins::load_manifest(&dir).unwrap();
        assert!(crate::plugins::read_contributions(&m, &dir).is_err());
        // a skill reached through a link isn't text the package holds
        std::fs::create_dir_all(outside.join("skill")).unwrap();
        manifest["contributes"]["recipes"][0]["path"] = json!("recipes/deps-check.md");
        manifest["contributes"]["skills"][0]["path"] = json!("linked/skill");
        std::fs::write(&manifest_at, manifest.to_string()).unwrap();
        let m = crate::plugins::load_manifest(&dir).unwrap();
        assert!(!crate::plugins::knowledge_only(&m, &dir));
    }
}

/// WHO SIGNED IT IS WHAT THE NODE CHECKED: a release proof that verifies
/// over the bytes that arrived records the key's fingerprint; one over
/// other bytes records nothing.
#[tokio::test]
async fn test_a_release_proof_counts_only_when_the_node_checks_it() {
    use base64::Engine;
    use ed25519_dalek::Signer;
    use sha2::{Digest, Sha256};
    let (_state, tmp) = state();
    let dir = package(tmp.path(), "1.0.0", RECIPE, false);
    let manifest = crate::plugins::load_manifest(&dir).unwrap();
    let (sk, public, fingerprint) = test_key();
    let bytes = b"the package's bytes".to_vec();
    let payload = crate::registry_client::release_payload(
        &manifest.name,
        &manifest.version,
        manifest.protocol,
        &[],
        &format!("{:x}", Sha256::digest(&bytes)),
        "someone",
    );
    let sig =
        base64::engine::general_purpose::STANDARD.encode(sk.sign(payload.as_bytes()).to_bytes());
    let other = tmp.path().join("other");
    let other = package(&other, "1.0.0", RECIPE, false);
    assert_eq!(
        crate::registry_client::check_upload_proof(
            &other,
            &manifest,
            b"other bytes",
            "someone",
            &public,
            &sig,
            None
        ),
        None,
        "signed over other bytes"
    );
    assert_eq!(crate::registry_client::verified_signer(&other), None);
    assert_eq!(
        crate::registry_client::check_upload_proof(
            &dir, &manifest, &bytes, "someone", &public, &sig, None
        ),
        Some(fingerprint.clone())
    );
    assert_eq!(
        crate::registry_client::verified_signer(&dir),
        Some(fingerprint)
    );
}

/// An ember switched off brings nothing to a run, and one taken off the
/// list leaves nothing behind; adopting is at the text the owner read.
#[tokio::test]
async fn test_only_a_live_embers_text_is_used_and_only_as_read() {
    let (state, tmp) = state();
    new_agent(
        &state,
        "Desk hand",
        json!({"workdir": tmp.path().display().to_string()}),
    );
    crate::plugins::install_from_dir(&state, &package(tmp.path(), "1.0.0", RECIPE, false), None)
        .unwrap();
    let owner = Actor::new("human:dashboard");
    assert!(
        state
            .store
            .adopt_contribution(
                &owner,
                "deps-pack",
                "recipe",
                "recipes/deps-check.md",
                true,
                "sha256:not-it",
                &[]
            )
            .is_err(),
        "a text changed since it was read"
    );
    state
        .store
        .adopt_contribution(
            &owner,
            "deps-pack",
            "recipe",
            "recipes/deps-check.md",
            true,
            &read(&state),
            &[],
        )
        .unwrap();
    assert!(recipes::draft(&state, ID, &fields()).is_ok());
    state
        .store
        .set_plugin_enabled(&owner, "deps-pack", false)
        .unwrap();
    assert!(
        recipes::draft(&state, ID, &fields()).is_err(),
        "switched off"
    );
    assert!(recipes::list(&state).unwrap().iter().all(|r| r["id"] != ID));
    state
        .store
        .set_plugin_enabled(&owner, "deps-pack", true)
        .unwrap();
    assert!(recipes::draft(&state, ID, &fields()).is_ok());
    state.store.unlist_plugin(&owner, "deps-pack").unwrap();
    assert!(state
        .store
        .ember_contributions(Some("deps-pack"))
        .unwrap()
        .is_empty());
}

/// A draft judges an ember's recipe as the run will — tainted, so an action
/// the policy does on its own is asked first; and a title two embers bring
/// names neither.
#[tokio::test]
async fn test_a_draft_of_an_ember_recipe_is_judged_as_its_run_and_titles_are_unique() {
    let (state, tmp) = state();
    let agent = new_agent(
        &state,
        "Desk hand",
        json!({"workdir": tmp.path().display().to_string()}),
    );
    state
        .store
        .set_policy(
            &super::order_tests::owner(),
            &agent.id,
            &json!({"modes": {"read": "auto"}}),
        )
        .unwrap();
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
            &read(&state),
            &[],
        )
        .unwrap();
    let d = recipes::draft(&state, ID, &fields()).unwrap();
    let read_class = d["decisions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["class"] == "read")
        .unwrap()
        .clone();
    assert_eq!(read_class["decision"], "ask", "{d}");
    // a second ember bringing a recipe of the same title
    let second = tmp.path().join("second");
    std::fs::create_dir_all(&second).unwrap();
    let other = package(&second, "1.0.0", RECIPE, false);
    let at = other.join("hearthember.json");
    let mut m: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&at).unwrap()).unwrap();
    m["name"] = json!("deps-pack-two");
    std::fs::write(&at, m.to_string()).unwrap();
    crate::plugins::install_from_dir(&state, &other, None).unwrap();
    let by_title = recipes::draft(&state, "deps check", &fields()).unwrap_err();
    assert!(
        format!("{by_title:#}").contains("more than one"),
        "{by_title:#}"
    );
}

/// Ask's `recipes` handle lists the owner's recipes and the ember recipes
/// they adopted; its first line says the result is all the owner's words
/// only while no publisher's recipe is shown.
#[tokio::test]
async fn test_asks_recipes_handle_marks_whose_words_it_shows() {
    let (state, tmp) = state();
    super::recipes::create(
        &state,
        "Weekly deps",
        "---recipe\nsummary: Lists updates.\nfield: repo | Repository | text\n---\nCheck {{repo}}.",
        false,
    )
    .unwrap();
    let only_mine = super::coordinator::run(&state, "recipes", &json!({})).unwrap();
    assert!(
        only_mine
            .lines()
            .next()
            .unwrap()
            .ends_with(super::coordinator::OWNERS_WORDS_ONLY),
        "{only_mine}"
    );
    assert!(
        only_mine.contains("repo (\"Repository\", text)"),
        "{only_mine}"
    );
    crate::plugins::install_from_dir(&state, &package(tmp.path(), "1.0.0", RECIPE, false), None)
        .unwrap();
    let unadopted = super::coordinator::run(&state, "recipes", &json!({})).unwrap();
    assert!(!unadopted.contains(ID), "not adopted: not offered");
    state
        .store
        .adopt_contribution(
            &Actor::new("human:dashboard"),
            "deps-pack",
            "recipe",
            "recipes/deps-check.md",
            true,
            &read(&state),
            &[],
        )
        .unwrap();
    let both = super::coordinator::run(&state, "recipes", &json!({})).unwrap();
    assert!(both.contains(ID));
    assert!(both.contains("its publisher's words"));
    assert!(!both
        .lines()
        .next()
        .unwrap()
        .ends_with(super::coordinator::OWNERS_WORDS_ONLY));
    let narrowed = super::coordinator::run(&state, "recipes", &json!({"query": "weekly"})).unwrap();
    assert!(narrowed.contains("Weekly deps") && !narrowed.contains(ID));
}

/// An upgrade keeps the version it replaced; a rollback stages it to
/// install again (as nobody's signed release); a pin is the owner's, and
/// an uninstall takes both away.
#[tokio::test]
async fn test_an_upgrade_keeps_one_version_back_and_a_pin_holds() {
    let (state, tmp) = state();
    crate::plugins::install_from_dir(&state, &package(tmp.path(), "1.0.0", RECIPE, false), None)
        .unwrap();
    assert!(
        crate::plugins::stage_previous(&state, "deps-pack").is_err(),
        "nothing kept yet"
    );
    crate::plugins::install_from_dir(&state, &package(tmp.path(), "1.1.0", RECIPE, false), None)
        .unwrap();
    let staged = crate::plugins::stage_previous(&state, "deps-pack").unwrap();
    assert_eq!(
        crate::plugins::load_manifest(&staged).unwrap().version,
        "1.0.0"
    );
    crate::plugins::install_from_dir(&state, &staged, None).unwrap();
    assert_eq!(
        state.store.plugin("deps-pack").unwrap().unwrap().version,
        "1.0.0"
    );
    // the one it replaced is the one kept now
    let again = crate::plugins::stage_previous(&state, "deps-pack").unwrap();
    assert_eq!(
        crate::plugins::load_manifest(&again).unwrap().version,
        "1.1.0"
    );
    assert_eq!(
        crate::plugins::set_pinned(&state, "deps-pack", true).unwrap(),
        vec!["deps-pack".to_string()]
    );
    assert!(crate::plugins::set_pinned(&state, "nothing-here", true).is_err());
    crate::plugins::uninstall(&state, "deps-pack").unwrap();
    assert!(crate::plugins::pinned(&state).is_empty());
    assert!(crate::plugins::stage_previous(&state, "deps-pack").is_err());
}

/// An ember's recipe can't carry a script check (its publisher would choose
/// the script); a reinstall after an uninstall keeps no earlier version.
#[tokio::test]
async fn test_a_publishers_script_check_is_refused_and_reinstall_keeps_nothing() {
    let (state, tmp) = state();
    let scripted = RECIPE.replace(
        "check: owner Did it list every advisory?\n",
        &format!("check: script verify.sh @ {}\n", "a".repeat(40)),
    );
    crate::plugins::install_from_dir(
        &state,
        &package(tmp.path(), "1.0.0", &scripted, false),
        None,
    )
    .unwrap();
    state
        .store
        .adopt_contribution(
            &Actor::new("human:dashboard"),
            "deps-pack",
            "recipe",
            "recipes/deps-check.md",
            true,
            &read(&state),
            &[],
        )
        .unwrap();
    let refused = recipes::draft(&state, ID, &fields()).unwrap_err();
    assert!(format!("{refused:#}").contains("script"), "{refused:#}");
    // uninstall, then a fresh install: nothing to roll back to
    crate::plugins::uninstall(&state, "deps-pack").unwrap();
    let again = tmp.path().join("again");
    std::fs::create_dir_all(&again).unwrap();
    crate::plugins::install_from_dir(&state, &package(&again, "1.1.0", RECIPE, false), None)
        .unwrap();
    assert!(crate::plugins::stage_previous(&state, "deps-pack").is_err());
}

/// A recipe made from Ask's suggestion is tainted when that ask had read
/// words the owner didn't write.
#[tokio::test]
async fn test_a_suggestion_from_a_tainted_ask_taints_its_task() {
    let (state, tmp) = state();
    new_agent(
        &state,
        "Desk hand",
        json!({"workdir": tmp.path().display().to_string()}),
    );
    let made = super::recipes::create(
        &state,
        "Weekly deps",
        "---recipe\nsummary: Lists updates.\nfield: repo | Repository | text\n---\nCheck {{repo}}.",
        false,
    )
    .unwrap();
    let ask = state
        .store
        .ask_start(&Actor::new("human:dashboard"), "check my deps", None)
        .unwrap();
    state.store.ask_set_tainted(&ask, "a web page").unwrap();
    let mut input = fields();
    input.from_ask = Some(ask);
    let ran = recipes::run(&state, made["id"].as_str().unwrap(), &input).unwrap();
    let task = state
        .store
        .agent_task(ran["task"]["task"]["id"].as_str().unwrap())
        .unwrap()
        .unwrap();
    assert!(
        task.tainted
            .as_deref()
            .is_some_and(|t| t.contains("a web page")),
        "{:?}",
        task.tainted
    );
}

/// Sign `dir`'s package as `publisher` with the key from `seed`, the way
/// the CLI's registry install proves it (`check_upload_proof`).
fn prove(dir: &Path, seed: u8, publisher: &str) -> String {
    use base64::Engine;
    use ed25519_dalek::Signer;
    use sha2::{Digest, Sha256};
    let manifest = crate::plugins::load_manifest(dir).unwrap();
    let sk = ed25519_dalek::SigningKey::from_bytes(&[seed; 32]);
    let public = base64::engine::general_purpose::STANDARD.encode(sk.verifying_key().to_bytes());
    let bytes = format!("bytes of {}", dir.display()).into_bytes();
    let mut scopes = manifest.scopes.clone();
    scopes.sort();
    let payload = crate::registry_client::release_payload(
        &manifest.name,
        &manifest.version,
        manifest.protocol,
        &scopes,
        &format!("{:x}", Sha256::digest(&bytes)),
        publisher,
    );
    let sig =
        base64::engine::general_purpose::STANDARD.encode(sk.sign(payload.as_bytes()).to_bytes());
    crate::registry_client::check_upload_proof(
        dir, &manifest, &bytes, publisher, &public, &sig, None,
    )
    .expect("the proof verifies")
}

fn review_of(state: &AppState, dir: &Path) -> Vec<String> {
    let manifest = crate::plugins::load_manifest(dir).unwrap();
    let row = state.store.plugin(&manifest.name).unwrap();
    let (changes, _) = crate::plugins::with_contributions(
        state,
        crate::plugins::changes(row.as_ref(), &manifest),
        &manifest,
        dir,
    )
    .unwrap();
    changes.needs_review
}

/// AN UPDATE SIGNED BY ANOTHER KEY OR PUBLISHER IS NEVER TAKEN SILENTLY:
/// the node remembers who signed the version it installed, and an update
/// signed otherwise — or not signed at all, where the installed one was —
/// needs review; the same signer adds nothing.
#[tokio::test]
async fn test_an_update_from_another_signer_needs_review() {
    let (state, tmp) = state();
    let v1 = package(&tmp.path().join("a"), "1.0.0", RECIPE, false);
    let first = prove(&v1, 7, "someone");
    crate::plugins::install_from_dir(&state, &v1, None).unwrap();
    assert_eq!(
        crate::plugins::installed_signer(&state, "deps-pack").map(|s| s.fingerprint),
        Some(first.clone())
    );
    let same = package(&tmp.path().join("b"), "1.1.0", RECIPE, false);
    prove(&same, 7, "someone");
    assert!(review_of(&state, &same).is_empty());

    let other_key = package(&tmp.path().join("c"), "1.1.0", RECIPE, false);
    prove(&other_key, 9, "someone");
    let why = review_of(&state, &other_key);
    assert!(why.iter().any(|w| w.contains("another key")), "{why:?}");

    let other_publisher = package(&tmp.path().join("d"), "1.1.0", RECIPE, false);
    prove(&other_publisher, 7, "someone-else");
    let why = review_of(&state, &other_publisher);
    assert!(
        why.iter().any(|w| w.contains("another publisher")),
        "{why:?}"
    );

    let unsigned = package(&tmp.path().join("e"), "1.1.0", RECIPE, false);
    let why = review_of(&state, &unsigned);
    assert!(why.iter().any(|w| w.contains("no signature")), "{why:?}");
    // installing it unsigned keeps the last signer known
    crate::plugins::install_from_dir(&state, &unsigned, None).unwrap();
    assert_eq!(
        crate::plugins::installed_signer(&state, "deps-pack").map(|s| s.fingerprint),
        Some(first)
    );
    let why = review_of(&state, &other_key);
    assert!(why.iter().any(|w| w.contains("another key")), "{why:?}");
    // an uninstall forgets it
    crate::plugins::uninstall(&state, "deps-pack").unwrap();
    assert_eq!(crate::plugins::installed_signer(&state, "deps-pack"), None);
}

/// A package with its manifest in two top-level folders is refused: which
/// one would be installed, or signed, is in doubt.
#[tokio::test]
async fn test_a_package_with_two_manifests_is_refused() {
    use std::io::Write;
    let (state, _tmp) = state();
    let manifest = r#"{"protocol":1,"name":"two","version":"1.0.0","publisher":"p","scopes":[]}"#;
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut zip = zip::ZipWriter::new(&mut buf);
        let opts = zip::write::SimpleFileOptions::default();
        for folder in ["a", "b"] {
            zip.start_file(format!("{folder}/hearthember.json"), opts)
                .unwrap();
            zip.write_all(manifest.as_bytes()).unwrap();
        }
    }
    let bytes = buf.into_inner();
    assert!(crate::plugins::manifest_from_zip(&bytes).is_err());
    assert!(crate::plugins::stage_zip(&state, &bytes).is_err());
}

/// A private key never ships in a package.
#[test]
fn test_pack_refuses_a_key_file() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(
        tmp.path().join("hearthember.json"),
        r#"{"protocol":1,"name":"k","version":"1.0.0","scopes":[]}"#,
    )
    .unwrap();
    assert!(crate::plugins::pack_dir(tmp.path()).is_ok());
    std::fs::write(tmp.path().join("ember.key"), "c2VjcmV0").unwrap();
    let err = crate::plugins::pack_dir(tmp.path())
        .unwrap_err()
        .to_string();
    assert!(err.contains("private key"), "{err}");
}

/// A BLOCKED VERSION IS SWITCHED OFF AND WHAT IT BRINGS STOPS BEING USED,
/// once: the owner of a self-hosted node may switch it back on; a hosted
/// instance never does. A yanked one is only told about. Data is kept.
#[tokio::test]
async fn test_a_blocked_ember_is_switched_off_and_unadopted() {
    use crate::registry_trust::{Removal, Revocations};
    let (state, tmp) = state();
    crate::plugins::install_from_dir(&state, &package(tmp.path(), "1.0.0", RECIPE, false), None)
        .unwrap();
    let owner = Actor::new("human:dashboard");
    let item = state.store.ember_contributions(Some("deps-pack")).unwrap();
    let recipe = item.iter().find(|c| c.kind == "recipe").unwrap();
    state
        .store
        .adopt_contribution(
            &owner,
            "deps-pack",
            "recipe",
            &recipe.item,
            true,
            &recipe.digest,
            &[],
        )
        .unwrap();
    let removal = |action: &str| Revocations {
        version: 1,
        entries: vec![Removal {
            name: "deps-pack".into(),
            version: "1.0.0".into(),
            sha256: None,
            action: action.into(),
            reason: "malware".into(),
            at: "2026-12-01T00:00:00Z".into(),
        }],
        revoked_keys: vec![],
    };
    // yanked: told, nothing switched off
    let acted = crate::registry_client::apply_removals(&state, &removal("yanked"), false).unwrap();
    assert_eq!(acted.len(), 1);
    assert!(state.store.plugin("deps-pack").unwrap().unwrap().enabled);
    // blocked: off, unadopted, blocked recorded
    let acted = crate::registry_client::apply_removals(&state, &removal("blocked"), false).unwrap();
    assert_eq!(acted.len(), 1);
    assert!(!state.store.plugin("deps-pack").unwrap().unwrap().enabled);
    assert!(state
        .store
        .ember_contributions(Some("deps-pack"))
        .unwrap()
        .iter()
        .all(|c| !c.adopted()));
    assert!(crate::registry_client::is_blocked(
        &state,
        "deps-pack",
        "1.0.0"
    ));
    // the owner switches it back on; the next check leaves it be
    crate::plugins::set_enabled(&state, "deps-pack", true).unwrap();
    let acted = crate::registry_client::apply_removals(&state, &removal("blocked"), false).unwrap();
    assert!(acted.is_empty());
    assert!(state.store.plugin("deps-pack").unwrap().unwrap().enabled);
    // a hosted instance acts every time
    let acted = crate::registry_client::apply_removals(&state, &removal("blocked"), true).unwrap();
    assert_eq!(acted.len(), 1);
    assert!(!state.store.plugin("deps-pack").unwrap().unwrap().enabled);
}
