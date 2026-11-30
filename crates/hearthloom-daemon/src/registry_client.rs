//! Daemon-side ember-registry client — the registry spec's §5 install
//! contract (resolve → fetch → sha256 → publisher Ed25519 → registry
//! counter-sign), shared by the dashboard gallery, remote CLI installs,
//! and (later) provisioner auto-provisioning. Staging lands in the same
//! .staging dir as a zip upload; the EXISTING /v1/plugins/install
//! completes it, so the human scope grant is unchanged.
//!
//! Cloud policy is enforced HERE, not in the UI: on a cloud node the
//! index proxy always asks `context=cloud`, and stage() refuses embers
//! that aren't cloud-eligible + counter-signed, and any manifest whose
//! placement is `local`.

use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};

use crate::AppState;

/// The ember registry this node's gallery, search and installs use:
/// `HEARTHLOOM_EMBER_REGISTRY`, else the older `HEARTHLOOM_REGISTRY_URL` —
/// in `~/.hearthloom/.env`, the environment, or a hosted image's defaults
/// (`public` names the public registry). Unset means none: no gallery. A
/// personal self-hosted node talks to no outside service its owner didn't
/// configure (Hearthlaunch is one compatible registry). Host updates and
/// sign-in relays have settings of their own (`update_channel`, `relay`).
pub fn configured_registry() -> Option<String> {
    hearthloom_core::registry::ember_registry()
}

/// Where the host's update check looks (`HEARTHLOOM_UPDATE_CHANNEL_URL`,
/// else the older setting). None: no update check.
pub fn update_channel() -> Option<String> {
    hearthloom_core::registry::update_channel()
}

/// Where the shared Google sign-in client and the ember sign-in relays live
/// (`HEARTHLOOM_RELAY_URL`, else the older setting).
pub fn relay() -> Option<String> {
    hearthloom_core::registry::relay()
}

fn http() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(120))
        .build()
        .unwrap_or_default()
}

fn urlencode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            other => format!("%{other:02X}"),
        })
        .collect()
}

/// A registry root's discovery document (`/.well-known/hearth-registry`)
/// and its v1 base (`base`, else `<root>/registry/v1`). An absent or
/// unreadable document is an empty one: an older registry.
async fn discover(root: &str) -> (String, Value) {
    let root = root.trim_end_matches('/');
    let doc: Value = match http()
        .get(format!("{root}/.well-known/hearth-registry"))
        .send()
        .await
    {
        Ok(res) if res.status().is_success() => res.json().await.unwrap_or_default(),
        _ => Value::Null,
    };
    let base = doc
        .get("base")
        .and_then(|b| b.as_str())
        .map(String::from)
        .unwrap_or_else(|| format!("{root}/registry/v1"));
    (base, doc)
}

/// The key a discovery document says the registry approves with.
fn counter_sign_key(doc: &Value) -> Option<String> {
    doc.pointer("/counterSign/publicKey")
        .and_then(|k| k.as_str())
        .filter(|k| !k.is_empty())
        .map(String::from)
}

/// Is `url` on the same origin (scheme, host, port) as `root`? A registry
/// names its own files only.
pub fn same_origin(url: &str, root: &str) -> bool {
    match (reqwest::Url::parse(url), reqwest::Url::parse(root)) {
        (Ok(a), Ok(b)) => a.origin() == b.origin(),
        _ => false,
    }
}

/// What this node learned of a registry's keys: roots a verified
/// `keys.json` added, and the highest version seen. Node-local.
fn trust_state_key(root: &str) -> String {
    format!("registry.trust.{}", root.trim_end_matches('/'))
}

/// Settle a registry's approval key (`registry_trust`): fetch its
/// `keys.json` when discovery names one on its own origin, check it against
/// the roots this node trusts for it, and remember what a verified one
/// taught.
pub async fn key_standing(
    state: &AppState,
    root: &str,
    doc: &Value,
) -> crate::registry_trust::KeyStanding {
    use crate::registry_trust as trust;
    let root = hearthloom_core::registry::normalize(root);
    let mut saved: Value = state
        .store
        .consolidation_state(&trust_state_key(&root))
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .filter(|v: &Value| v.is_object())
        .unwrap_or_else(|| json!({}));
    // the root keys the last verified key list named
    let known: Vec<String> = saved
        .get("root_keys")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    let last_version = saved.get("version").and_then(|v| v.as_u64());
    let requires_root = hearthloom_core::registry::is_public(&root);
    let roots = trust::trusted_roots(&root, &known);
    let keys_doc = match doc.get("keys").and_then(|v| v.as_str()) {
        Some(url) if (requires_root || !roots.is_empty()) && same_origin(url, &root) => {
            match http().get(url).send().await {
                Ok(res) if res.status().is_success() => res.json::<Value>().await.ok(),
                _ => None,
            }
        }
        _ => None,
    };
    let standing = trust::settle(
        &root,
        counter_sign_key(doc).as_deref(),
        keys_doc.as_ref(),
        requires_root,
        &roots,
        last_version,
        // a pin holds for every registry this node uses: a request naming
        // another one never steps around it
        trust::configured_pin().as_deref(),
        chrono::Utc::now(),
    );
    if let trust::KeyStanding::PinnedRoot(keys) = &standing {
        // each verified list replaces the roots: one it drops stops counting
        saved["root_keys"] = json!(keys.root);
        saved["version"] = json!(keys.version);
        let _ = state
            .store
            .set_consolidation_state(&trust_state_key(&root), &saved.to_string());
    }
    standing
}

/// The registry a request names (`public`, or an address), or the
/// configured one when it names none — in one spelling. A request naming
/// `public` while this build names no public registry is refused, never
/// sent elsewhere; and a hosted instance uses only the registry it was set
/// up with.
pub fn requested_registry(requested: Option<String>) -> Result<String> {
    let configured = configured_registry();
    let root = match requested.filter(|r| !r.trim().is_empty()) {
        Some(r) => hearthloom_core::registry::registry_root(&r)
            .ok_or_else(|| anyhow!("`public` names no registry in this build yet"))?,
        None => configured.clone().ok_or_else(|| {
            anyhow!("no ember registry is configured (set HEARTHLOOM_EMBER_REGISTRY, or `public`)")
        })?,
    };
    if is_cloud()
        && !configured
            .as_deref()
            .is_some_and(|c| hearthloom_core::registry::same_registry(c, &root))
    {
        bail!("a hosted instance installs only from the registry it was set up with");
    }
    Ok(root)
}

fn is_cloud() -> bool {
    crate::monitor::node_kind() == "cloud"
}

/// Staging dirs THIS process verified (signature + countersignature on
/// a hosted node). A hosted node installs only from these — a marker
/// file inside the staged package would be forgeable by the zip
/// itself, an in-memory set is not. Lost on restart: re-stage.
fn verified_stages(
) -> &'static std::sync::Mutex<std::collections::HashMap<std::path::PathBuf, Option<String>>> {
    static SET: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<std::path::PathBuf, Option<String>>>,
    > = std::sync::OnceLock::new();
    SET.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

pub fn is_verified_stage(path: &std::path::Path) -> bool {
    let Ok(canon) = path.canonicalize() else {
        return false;
    };
    verified_stages().lock().unwrap().contains_key(&canon)
}

/// Packages an upload brought with a release signature THIS process
/// checked (the CLI's registry install sends one): who signed them, by the
/// fingerprint of the key that verified, and nothing else — unlike
/// `verified_stages`, they don't count as registry-verified on a hosted
/// node (no countersignature was checked). In memory: lost on restart.
fn signed_stages(
) -> &'static std::sync::Mutex<std::collections::HashMap<std::path::PathBuf, String>> {
    static SET: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<std::path::PathBuf, String>>,
    > = std::sync::OnceLock::new();
    SET.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

/// The publisher handle a staged package's verified release signature
/// named (beside `verified_stages` / `signed_stages`, filled at the same
/// two places). In memory, like them.
fn stage_publishers(
) -> &'static std::sync::Mutex<std::collections::HashMap<std::path::PathBuf, String>> {
    static SET: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<std::path::PathBuf, String>>,
    > = std::sync::OnceLock::new();
    SET.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

/// The publisher a staged package's release signature named, as this
/// process checked it (`verified_signer` holds the key). None when no
/// signature was checked.
pub fn verified_publisher(path: &std::path::Path) -> Option<String> {
    let canon = path.canonicalize().ok()?;
    verified_signer(&canon)?;
    stage_publishers().lock().unwrap().get(&canon).cloned()
}

/// WHO SIGNED A STAGED PACKAGE, as this process checked it: the
/// fingerprint (`key_fingerprint`) of the public key its release signature
/// verified under — on the node's own registry stage, or from the proof an
/// upload carried (`check_upload_proof`). Never a key id (ids are a
/// publisher's own names, and another publisher can use the same one), and
/// never what a request says.
pub fn verified_signer(path: &std::path::Path) -> Option<String> {
    let canon = path.canonicalize().ok()?;
    if let Some(Some(by)) = verified_stages().lock().unwrap().get(&canon).cloned() {
        return Some(by);
    }
    signed_stages().lock().unwrap().get(&canon).cloned()
}

/// A public key's fingerprint: `ed25519:` and the first 32 hex digits of
/// the SHA-256 of its 32 bytes. None for anything that isn't one.
pub fn key_fingerprint(pubkey_b64: &str) -> Option<String> {
    use base64::Engine;
    use sha2::{Digest, Sha256};
    let bytes: [u8; 32] = base64::engine::general_purpose::STANDARD
        .decode(pubkey_b64.trim())
        .ok()?
        .try_into()
        .ok()?;
    ed25519_dalek::VerifyingKey::from_bytes(&bytes).ok()?;
    let hex = format!("{:x}", Sha256::digest(bytes));
    Some(format!("ed25519:{}", &hex[..32]))
}

/// Is this a key fingerprint as `key_fingerprint` writes them?
pub fn is_fingerprint(s: &str) -> bool {
    s.strip_prefix("ed25519:").is_some_and(|h| {
        h.len() == 32
            && h.bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    })
}

/// The release signature an upload came with (the CLI checked it against
/// the registry before sending the bytes): checked again here, over the
/// package's own name, version, protocol and scopes and the SHA-256 of the
/// bytes that arrived, with the public key it names. A match records who
/// signed the staged package (`signed_stages`) and returns the key's
/// fingerprint; anything else records nothing — the package then counts
/// as nobody's in particular, never refused for it.
pub fn check_upload_proof(
    staged: &std::path::Path,
    manifest: &crate::plugins::Manifest,
    bytes: &[u8],
    publisher: &str,
    pubkey_b64: &str,
    sig_b64: &str,
    protocol: Option<i64>,
) -> Option<String> {
    use sha2::{Digest, Sha256};
    let fingerprint = key_fingerprint(pubkey_b64)?;
    let mut scopes = manifest.scopes.clone();
    scopes.sort();
    let payload = release_payload(
        &manifest.name,
        &manifest.version,
        protocol.unwrap_or(manifest.protocol),
        &scopes,
        &format!("{:x}", Sha256::digest(bytes)),
        publisher,
    );
    verify_ed25519(pubkey_b64, &payload, sig_b64).ok()?;
    let canon = staged.canonicalize().ok()?;
    stage_publishers()
        .lock()
        .unwrap()
        .insert(canon.clone(), publisher.to_string());
    signed_stages()
        .lock()
        .unwrap()
        .insert(canon, fingerprint.clone());
    Some(fingerprint)
}

/// May a package that did NOT come through the registry install here?
/// Yes on a user's own machine; on a hosted node only when its operator
/// opted in (`HEARTHLOOM_ALLOW_UNREVIEWED_EMBERS=1` — a DIY cloud node
/// may run anything; a hearthlaunch tenant never sets it).
pub fn unreviewed_install_allowed() -> bool {
    !is_cloud()
        || std::env::var("HEARTHLOOM_ALLOW_UNREVIEWED_EMBERS")
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false)
}

/// Proxy the registry index for the dashboard gallery. Auto-appends
/// `context=cloud` on cloud nodes; 60s cache keyed by (root, q).
pub async fn index(root: Option<String>, q: &str) -> Result<Value> {
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};
    static CACHE: OnceLock<Mutex<std::collections::HashMap<String, (Instant, Value)>>> =
        OnceLock::new();
    if root.is_none() && configured_registry().is_none() {
        // No registry configured: an empty gallery, said plainly.
        return Ok(json!({"embers": [], "configured": false}));
    }
    let root = requested_registry(root)?;
    let key = format!("{root}|{q}|{}", is_cloud());
    let cache = CACHE.get_or_init(|| Mutex::new(std::collections::HashMap::new()));
    if let Some((at, value)) = cache.lock().unwrap().get(&key) {
        if at.elapsed() < Duration::from_secs(60) {
            return Ok(value.clone());
        }
    }
    let (base, _) = discover(&root).await;
    let mut url = format!("{base}/index?q={}", urlencode(q));
    if is_cloud() {
        url.push_str("&context=cloud");
    }
    let mut value: Value = http()
        .get(url)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let cloud = is_cloud();
    if let Some(list) = value.get_mut("embers").and_then(|v| v.as_array_mut()) {
        list.retain(|e| index_entry_matches(e, q, cloud));
    }
    let mut c = cache.lock().unwrap();
    if c.len() > 32 {
        c.clear();
    }
    c.insert(key, (Instant::now(), value.clone()));
    Ok(value)
}

/// What a registry publishes beyond its read API, checked: its snapshot
/// (every file the install reads must match it), its removals, and the keys
/// its v2 approvals are signed with. A registry pinned by its root must
/// publish a valid snapshot and removals list, or nothing installs from it.
pub struct RegistryChecks {
    pub snapshot: Option<crate::registry_trust::Snapshot>,
    pub revocations: Option<crate::registry_trust::Revocations>,
    pub public_keys: Vec<String>,
    pub hosted_keys: Vec<String>,
}

/// A signed registry file discovery names (on the registry's own origin):
/// None when discovery names none — an older registry; Err when it names
/// one that can't be read or parsed.
async fn signed_file(root: &str, doc: &Value, field: &str) -> Result<Option<(Vec<u8>, Value)>> {
    let Some(url) = doc.get(field).and_then(|v| v.as_str()) else {
        return Ok(None);
    };
    if !same_origin(url, root) {
        bail!("the registry names its {field} file on another address");
    }
    let res = http()
        .get(url)
        .send()
        .await
        .map_err(|_| anyhow!("the registry's {field} file couldn't be read"))?;
    if !res.status().is_success() {
        bail!(
            "the registry's {field} file couldn't be read ({})",
            res.status()
        );
    }
    let bytes = res.bytes().await?.to_vec();
    let value = serde_json::from_slice(&bytes)
        .map_err(|_| anyhow!("the registry's {field} file isn't JSON"))?;
    Ok(Some((bytes, value)))
}

/// Load and check a registry's snapshot and removals for an install. A
/// registry whose keys don't check out (a pinned root or key that doesn't
/// verify) is refused outright; one pinned by its root must publish both
/// files; under any pin, removals it names must verify, never go back in
/// version, and (with a snapshot) match it.
pub async fn registry_checks(
    state: &AppState,
    root: &str,
    doc: &Value,
    standing: &crate::registry_trust::KeyStanding,
) -> Result<RegistryChecks> {
    use crate::registry_trust::{self as trust, KeyStanding};
    let root = root.trim_end_matches('/');
    if let KeyStanding::Refused(why) = standing {
        bail!("this registry's keys don't check out here: {why} — refusing");
    }
    let discovered: Vec<String> = counter_sign_key(doc).into_iter().collect();
    // hosted approvals: the hosted provider's own key — the pinned one when
    // set; else, as before, the key an unpinned/pinned-key registry names
    let pin: Vec<String> = trust::configured_pin().into_iter().collect();
    let (public_keys, hosted_keys, snapshot_keys, root_pinned) = match standing {
        KeyStanding::PinnedRoot(keys) => (
            keys.approval.clone(),
            pin.clone(),
            keys.snapshot.clone(),
            true,
        ),
        KeyStanding::PinnedKey | KeyStanding::Unpinned => (
            discovered.clone(),
            if pin.is_empty() {
                discovered.clone()
            } else {
                pin.clone()
            },
            Vec::new(),
            false,
        ),
        KeyStanding::Refused(_) => unreachable!("refused above"),
    };
    let mut saved: Value = state
        .store
        .consolidation_state(&trust_state_key(root))
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .filter(|v: &Value| v.is_object())
        .unwrap_or_else(|| json!({}));
    let snapshot = if root_pinned {
        let (_, doc) = signed_file(root, doc, "snapshot")
            .await
            .map_err(|e| anyhow!("{e:#} — refusing"))?
            .ok_or_else(|| anyhow!("the registry publishes no snapshot — refusing"))?;
        let snapshot = trust::verify_snapshot(
            &doc,
            &snapshot_keys,
            root,
            saved.get("snapshot").and_then(|v| v.as_u64()),
            chrono::Utc::now(),
        )
        .map_err(|e| anyhow!("{e:#} — refusing"))?;
        saved["snapshot"] = json!(snapshot.version);
        Some(snapshot)
    } else {
        None
    };
    // removals count only under a key this node pinned
    let removal_keys = match standing {
        KeyStanding::PinnedRoot(keys) => keys.approval.clone(),
        KeyStanding::PinnedKey => discovered,
        _ => Vec::new(),
    };
    let revocations = if removal_keys.is_empty() {
        None
    } else {
        match signed_file(root, doc, "revocations")
            .await
            .map_err(|e| anyhow!("{e:#} — refusing"))?
        {
            Some((bytes, file)) => {
                if let Some(snapshot) = &snapshot {
                    snapshot
                        .vouches("revocations.json", &bytes)
                        .map_err(|e| anyhow!("{e:#} — refusing"))?;
                }
                let removals = trust::verify_revocations(&file, &removal_keys, root)
                    .map_err(|e| anyhow!("{e:#} — refusing"))?;
                if let Some(last) = saved.get("removals").and_then(|v| v.as_u64()) {
                    if removals.version < last {
                        bail!(
                            "the registry's removals list went back from version {last} to {} — refusing",
                            removals.version
                        );
                    }
                }
                saved["removals"] = json!(removals.version);
                Some(removals)
            }
            None if root_pinned => bail!("the registry publishes no removals list — refusing"),
            // an older registry that publishes none
            None => None,
        }
    };
    let _ = state
        .store
        .set_consolidation_state(&trust_state_key(root), &saved.to_string());
    Ok(RegistryChecks {
        snapshot,
        revocations,
        public_keys,
        hosted_keys,
    })
}

/// GET a read-API file and parse it, checked against the snapshot when the
/// registry publishes one (`path` relative to the base, as the snapshot
/// lists it).
async fn read_api(
    http: &reqwest::Client,
    base: &str,
    path: &str,
    snapshot: Option<&crate::registry_trust::Snapshot>,
) -> Result<Value> {
    let res = http
        .get(format!("{base}/{path}"))
        .send()
        .await
        .with_context(|| format!("couldn't reach the registry at {base}"))?
        .error_for_status()?;
    let bytes = res.bytes().await?;
    if let Some(snapshot) = snapshot {
        snapshot.vouches(path, &bytes)?;
    }
    serde_json::from_slice(&bytes).map_err(|_| anyhow!("{path} isn't JSON"))
}

/// What this node did about removals for embers it has installed, keyed
/// `name@version@action@at` — each removal is acted on once, so an owner
/// who switches a blocked ember back on (a self-hosted node) isn't
/// overruled the next day. Node-local.
pub const REMOVALS_HANDLED: &str = "embers.removals_handled";

/// Installed versions the registry blocked (`name@version`): a hosted
/// instance never switches one back on (`plugins::set_enabled`).
pub const BLOCKED: &str = "embers.blocked";

fn string_set(state: &AppState, key: &str) -> std::collections::BTreeSet<String> {
    state
        .store
        .consolidation_state(key)
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

fn save_string_set(state: &AppState, key: &str, set: &std::collections::BTreeSet<String>) {
    if let Ok(raw) = serde_json::to_string(set) {
        let _ = state.store.set_consolidation_state(key, &raw);
    }
}

/// Is this installed version one the registry blocked?
pub fn is_blocked(state: &AppState, name: &str, version: &str) -> bool {
    string_set(state, BLOCKED).contains(&format!("{name}@{version}"))
}

/// Check the configured registry's removals against what this node has
/// installed, and act (protocol §4.3): a `blocked` version — or one signed
/// with a key the registry revoked — is switched off (its key refused, its
/// pages' tokens revoked) and everything it brought un-adopted, and the
/// owner is told; a `yanked` one is only told about. Data is never touched.
/// Each removal is acted on once on a self-hosted node; a hosted instance
/// acts every time. The daily `ember_removals` pass and `ember check` run it.
pub async fn check_installed_removals(state: &AppState) -> Result<Value> {
    let Some(root) = configured_registry() else {
        return Ok(json!({"checked": false, "why": "no ember registry is configured"}));
    };
    let (_, doc) = discover(&root).await;
    let standing = key_standing(state, &root, &doc).await;
    let checks = registry_checks(state, &root, &doc, &standing).await?;
    let Some(removals) = checks.revocations else {
        return Ok(json!({"checked": false,
            "why": "this registry publishes no removals list this node can trust"}));
    };
    let acted = apply_removals(state, &removals, is_cloud())?;
    Ok(json!({"checked": true, "registry": root, "acted": acted}))
}

/// Act on a verified removals list for what's installed here (see
/// `check_installed_removals`); what was acted on.
pub fn apply_removals(
    state: &AppState,
    removals: &crate::registry_trust::Revocations,
    cloud: bool,
) -> Result<Vec<Value>> {
    let mut handled = string_set(state, REMOVALS_HANDLED);
    let mut blocked = string_set(state, BLOCKED);
    let mut acted = Vec::new();
    for row in state.store.list_plugins()? {
        let signer = crate::plugins::installed_signer(state, &row.name);
        let removal = removals
            .covering(&row.name, &row.version, None)
            .cloned()
            .or_else(|| {
                let s = signer.as_ref()?;
                let publisher = s.publisher.as_deref()?;
                removals.key_revoked(publisher, &s.fingerprint).then(|| {
                    crate::registry_trust::Removal {
                        name: row.name.clone(),
                        version: row.version.clone(),
                        sha256: None,
                        action: "blocked".into(),
                        reason: "the key it's signed with was revoked".into(),
                        at: String::new(),
                    }
                })
            });
        let Some(removal) = removal else { continue };
        let key = format!(
            "{}@{}@{}@{}",
            row.name, row.version, removal.action, removal.at
        );
        if handled.contains(&key) && !(cloud && removal.action == "blocked") {
            continue;
        }
        let reason = if removal.reason.is_empty() {
            "no reason given".to_string()
        } else {
            removal.reason.clone()
        };
        if removal.action == "blocked" {
            blocked.insert(format!("{}@{}", row.name, row.version));
            let mut done = Vec::new();
            if row.enabled {
                if let Err(e) = crate::plugins::set_enabled(state, &row.name, false) {
                    tracing::warn!("couldn't switch off {}: {e:#}", row.name);
                } else {
                    done.push("switched it off");
                }
            }
            let owner = hearthloom_core::store::Actor::new("system:registry");
            let mut unadopted = 0;
            for c in state.store.ember_contributions(Some(&row.name))? {
                if c.adopted()
                    && state
                        .store
                        .adopt_contribution(&owner, &row.name, &c.kind, &c.item, false, "", &[])
                        .is_ok()
                {
                    unadopted += 1;
                }
            }
            if unadopted > 0 {
                done.push("stopped using what it brings");
            }
            if !handled.contains(&key) {
                crate::provisioner::notify_system(
                    state,
                    "high",
                    &format!("The registry blocked {} {}", row.name, row.version),
                    &format!(
                        "Reason: {reason}. Hearthloom {}; its data is kept.{}",
                        if done.is_empty() {
                            "found it already off".to_string()
                        } else {
                            done.join(" and ")
                        },
                        if cloud {
                            ""
                        } else {
                            " You can switch it back on from Integrations → Embers if you trust it."
                        }
                    ),
                    Some(&format!("registry-removal:{key}")),
                );
            }
        } else if !handled.contains(&key) {
            crate::provisioner::notify_system(
                state,
                "medium",
                &format!("The registry withdrew {} {}", row.name, row.version),
                &format!(
                    "Reason: {reason}. It keeps running here, but the registry no longer offers this version."
                ),
                Some(&format!("registry-removal:{key}")),
            );
        }
        handled.insert(key);
        acted.push(json!({"name": row.name, "version": row.version,
                          "action": removal.action, "reason": reason}));
    }
    save_string_set(state, REMOVALS_HANDLED, &handled);
    save_string_set(state, BLOCKED, &blocked);
    Ok(acted)
}

pub struct Staged {
    pub path: std::path::PathBuf,
    pub name: String,
    pub version: String,
    pub scopes: Vec<String>,
    pub publisher: String,
    pub reviewed: bool,
    pub placement: String,
    pub requires_host: Option<String>,
    /// Public addresses the ember will serve (manifest `publish`).
    pub publishes: Vec<String>,
    /// What's installed under the name now (version, granted scopes).
    pub installed: Option<serde_json::Value>,
    /// What this package changes against it (`plugins::changes`).
    pub changes: crate::plugins::Changes,
    /// Its recipes and skills, text in full, for the consent screen.
    pub contributions: Vec<serde_json::Value>,
    /// Text only: no program, pages or public files (installs keyless).
    pub knowledge_only: bool,
    /// What the consent screen says about the registry's approval key
    /// (not pinned, or pinned and not matching), when anything.
    pub registry_note: Option<String>,
    /// `human` (a person at the registry reviewed this version — a v2
    /// approval), `approved` (the registry approved these bytes) or `none`.
    pub review: &'static str,
}

/// What the publisher signed is what the package asks for (0.5.102): the
/// consent screens show the signed record's scopes and version, and the
/// install grants from the package's own manifest — so the two must agree.
pub fn matches_signed_release(
    manifest: &crate::plugins::Manifest,
    version: &str,
    scopes: &[String],
) -> Result<()> {
    if manifest.version != version {
        bail!(
            "the package says it's version {:?}, but its signed release is {version:?} — refusing",
            manifest.version
        );
    }
    let set = |list: &[String]| {
        let mut s = list.to_vec();
        s.sort();
        s.dedup();
        s
    };
    if set(&manifest.scopes) != set(scopes) {
        bail!(
            "the package asks for {}, but its signed release names {} — refusing",
            set(&manifest.scopes).join(", "),
            set(scopes).join(", ")
        );
    }
    Ok(())
}

/// Download + verify + extract to .staging. The caller (dashboard/CLI)
/// shows the scopes and calls /v1/plugins/install to finish.
pub async fn stage(
    state: &AppState,
    root: Option<String>,
    name: &str,
    version: Option<String>,
) -> Result<Staged> {
    // Both end up in registry URLs: a name or version holding '/' or '..'
    // would address some other path on the registry host.
    if !crate::plugins::valid_ember_name(name) {
        bail!("{name:?} isn't an ember name (1-40 chars of [a-z0-9-])");
    }
    let root = requested_registry(root)?;
    let (base, doc) = discover(&root).await;
    let standing = key_standing(state, &root, &doc).await;
    // a registry pinned by its root serves its read API from its own origin:
    // the discovery document (which no signature covers) can't send the
    // install elsewhere
    if matches!(standing, crate::registry_trust::KeyStanding::PinnedRoot(_))
        && !same_origin(&base, &root)
    {
        bail!("the registry's read API isn't on its own address — refusing");
    }
    let discovered = counter_sign_key(&doc);
    let org_key = standing
        .approval_key(discovered.as_deref())
        .map(String::from);
    let checks = registry_checks(state, &root, &doc, &standing).await?;
    let http = http();
    let page = read_api(
        &http,
        &base,
        &format!("embers/{name}"),
        checks.snapshot.as_ref(),
    )
    .await
    .map_err(|e| match e.downcast_ref::<reqwest::Error>() {
        Some(r) if r.status().is_some() => anyhow!("{name} isn't in this registry"),
        _ => e,
    })?;
    let cloud_eligible = page
        .pointer("/ember/cloudEligible")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if is_cloud() && !cloud_eligible {
        bail!("{name} isn't approved for hosted instances");
    }
    let version = match version {
        Some(v) => v,
        None => page
            .pointer("/ember/latestVersion")
            .and_then(|v| v.as_str())
            .ok_or_else(|| anyhow!("{name} has no released versions"))?
            .to_string(),
    };
    if !valid_version(&version) {
        bail!("{version:?} isn't a version");
    }
    let record = read_api(
        &http,
        &base,
        &format!("embers/{name}/{version}"),
        checks.snapshot.as_ref(),
    )
    .await?;

    let download = record
        .get("download")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow!("the version record carries no download URL"))?;
    let bytes = http
        .get(download)
        .send()
        .await?
        .error_for_status()?
        .bytes()
        .await?;
    let digest = {
        use sha2::Digest;
        format!("{:x}", sha2::Sha256::digest(&bytes))
    };
    let want = record
        .get("artifactSha256")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if digest != want {
        bail!("artifact hash mismatch (got {digest}, registry says {want}) — refusing");
    }

    let publisher = record
        .get("publisher")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    // a handle goes into a registry URL: a plain one only
    if !crate::plugins::valid_ember_name(&publisher) {
        bail!("the version record names {publisher:?}, which isn't a publisher handle — refusing");
    }
    let sig = record.get("signature").cloned().unwrap_or_default();
    let key_id = sig.get("keyId").and_then(|v| v.as_str()).unwrap_or("");
    let pub_doc = read_api(
        &http,
        &base,
        &format!("publishers/{publisher}"),
        checks.snapshot.as_ref(),
    )
    .await?;
    let pubkey = publisher_key(
        &pub_doc,
        &publisher,
        key_id,
        record.get("publishedAt").and_then(|v| v.as_str()),
    )?;
    let mut scopes: Vec<String> = record
        .get("scopes")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|s| s.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    scopes.sort();
    let payload = release_payload(
        name,
        &version,
        record.get("protocol").and_then(|v| v.as_i64()).unwrap_or(1),
        &scopes,
        &digest,
        &publisher,
    );
    verify_ed25519(
        &pubkey,
        &payload,
        sig.get("sig").and_then(|v| v.as_str()).unwrap_or(""),
    )
    .context("developer signature verification FAILED — refusing")?;

    let reviewed = match (record.get("countersign").filter(|c| !c.is_null()), &org_key) {
        (Some(cs), Some(org_key)) => {
            // The registry SIGNS approvedAt at RFC3339 second precision
            // but may SERVE it with fractional seconds (a database
            // round-trip) — try verbatim, then normalized (a registry's
            // serving-side echo bug).
            let served = cs.get("approvedAt").and_then(|v| v.as_str()).unwrap_or("");
            let operator = cs.get("operator").and_then(|v| v.as_str()).unwrap_or("");
            let sig = cs.get("sig").and_then(|v| v.as_str()).unwrap_or("");
            let normalized = chrono::DateTime::parse_from_rfc3339(served)
                .map(|t| {
                    t.with_timezone(&chrono::Utc)
                        .format("%Y-%m-%dT%H:%M:%SZ")
                        .to_string()
                })
                .unwrap_or_else(|_| served.to_string());
            let ok = [served.to_string(), normalized].iter().any(|ts| {
                verify_ed25519(org_key, &approval_payload(&digest, ts, operator), sig).is_ok()
            });
            if !ok {
                bail!("registry counter-signature verification FAILED — refusing");
            }
            true
        }
        _ => false,
    };
    // what the registry withdrew, and keys it revoked, install nowhere
    let signer = key_fingerprint(&pubkey).unwrap_or_default();
    if let Some(removals) = &checks.revocations {
        if let Some(e) = removals.covering(name, &version, Some(&digest)) {
            bail!(
                "the registry withdrew {name} {version} ({}): {} — refusing",
                e.action,
                if e.reason.is_empty() {
                    "no reason given"
                } else {
                    &e.reason
                }
            );
        }
        if removals.key_revoked(&publisher, &signer) {
            bail!("the registry revoked the key {name} {version} is signed with — refusing");
        }
    }
    let approvals = crate::registry_trust::check_approvals(
        &record,
        &digest,
        &signer,
        &checks.public_keys,
        &checks.hosted_keys,
    );
    let reviewed = reviewed || approvals.public.is_some();
    let review = if approvals.public == Some(true) {
        "human"
    } else if reviewed {
        "approved"
    } else {
        "none"
    };
    if is_cloud() {
        // a registry that approves per version for hosted instances is
        // held to that; one that doesn't, to its v1 approval
        if approvals.present && !approvals.hosted {
            bail!("{name} {version} isn't approved for hosted instances — refusing");
        }
        if !approvals.present && !reviewed {
            bail!(
                "{name} {version} isn't counter-signed — hosted instances install only reviewed embers"
            );
        }
    }

    // extract + parse with the real loader; placement gate on cloud
    let st = state.clone();
    let bytes_vec = bytes.to_vec();
    let (path, manifest) = tokio::task::spawn_blocking(move || -> Result<_> {
        let dir = crate::plugins::stage_zip(&st, &bytes_vec)?;
        let manifest = crate::plugins::load_manifest(&dir)?;
        Ok((dir, manifest))
    })
    .await
    .map_err(anyhow::Error::from)??;
    if manifest.name != name {
        bail!(
            "the package says it's {:?}, not {name:?} — refusing",
            manifest.name
        );
    }
    matches_signed_release(&manifest, &version, &scopes)?;
    let placement = manifest.effective_placement().to_string();
    let requires_host = manifest.host_requirement();
    if is_cloud() && placement == "local" {
        bail!("{name} reads the user's own machine (placement: local) — it can't run on a hosted instance");
    }
    if let Ok(canon) = path.canonicalize() {
        stage_publishers()
            .lock()
            .unwrap()
            .insert(canon.clone(), publisher.clone());
        verified_stages()
            .lock()
            .unwrap()
            .insert(canon, key_fingerprint(&pubkey));
    }
    let publishes = manifest.publish.iter().map(|p| p.path.clone()).collect();
    let row = state.store.plugin(&manifest.name)?;
    let (changes, contributions) = crate::plugins::with_contributions_blocking(
        state,
        crate::plugins::changes(row.as_ref(), &manifest),
        &manifest,
        &path,
    )
    .await?;
    let knowledge_only = crate::plugins::knowledge_only(&manifest, &path);
    let installed = row.map(
        |row| serde_json::json!({"version": row.version, "granted_scopes": row.granted_scopes}),
    );
    Ok(Staged {
        registry_note: standing.note(),
        review,
        installed,
        changes,
        contributions,
        knowledge_only,
        path,
        name: name.into(),
        version,
        scopes,
        publisher,
        reviewed,
        placement,
        requires_host,
        publishes,
    })
}

/// The public key a release names (`signature.keyId`), from its
/// publisher's record: an active key (`keys`), or one retired in good
/// standing after the release was published (`retiredKeys`, `retiredAt`
/// later than `publishedAt` — both must read as times). A revoked key
/// (`revokedKeys`) verifies nothing, whatever list also names it.
pub fn publisher_key(
    publisher_doc: &Value,
    publisher: &str,
    key_id: &str,
    published_at: Option<&str>,
) -> Result<String> {
    let find = |list: &str| {
        publisher_doc
            .get(list)
            .and_then(|v| v.as_array())
            .and_then(|keys| {
                keys.iter()
                    .find(|k| k.get("keyId").and_then(|v| v.as_str()) == Some(key_id))
            })
            .cloned()
    };
    let public_key = |k: &Value| {
        k.get("publicKey")
            .and_then(|v| v.as_str())
            .filter(|k| !k.is_empty())
            .map(String::from)
    };
    if let Some(revoked) = find("revokedKeys") {
        let why = revoked
            .get("reason")
            .and_then(|v| v.as_str())
            .map(|r| format!(" ({r})"))
            .unwrap_or_default();
        bail!("publisher {publisher}'s key {key_id} was revoked{why} — refusing");
    }
    if let Some(key) = find("keys").as_ref().and_then(public_key) {
        return Ok(key);
    }
    if let Some(retired) = find("retiredKeys") {
        let time = |s: Option<&str>| s.and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok());
        let retired_at = time(retired.get("retiredAt").and_then(|v| v.as_str()));
        return match (time(published_at), retired_at, public_key(&retired)) {
            (Some(published), Some(retired_at), Some(key)) if published < retired_at => Ok(key),
            (Some(_), Some(_), Some(_)) => bail!(
                "publisher {publisher}'s key {key_id} was retired before this release was published — refusing"
            ),
            _ => bail!(
                "publisher {publisher}'s key {key_id} is retired, and when can't be told against this release — refusing"
            ),
        };
    }
    bail!("publisher {publisher} has no active key {key_id} — refusing")
}

/// Does an index entry answer a search for `q` (case-insensitive, in its
/// name, display name or description; an empty `q` matches all), and may
/// this node install it (on a hosted node, only what's approved for hosted
/// instances)? A static registry ignores the query string, so every node
/// filters for itself.
pub fn index_entry_matches(entry: &Value, q: &str, cloud: bool) -> bool {
    if cloud
        && !entry
            .get("cloudEligible")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
    {
        return false;
    }
    let q = q.trim().to_lowercase();
    q.is_empty()
        || ["name", "displayName", "description"].iter().any(|k| {
            entry
                .get(*k)
                .and_then(|v| v.as_str())
                .is_some_and(|s| s.to_lowercase().contains(&q))
        })
}

pub fn release_payload(
    name: &str,
    version: &str,
    protocol: i64,
    sorted_scopes: &[String],
    sha256_hex: &str,
    publisher: &str,
) -> String {
    format!(
        "hearth-ember-release.v1\nname={name}\nversion={version}\nprotocol={protocol}\nscopes={}\nsha256={sha256_hex}\npublisher={publisher}\n",
        sorted_scopes.join(","),
    )
}

pub fn approval_payload(sha256_hex: &str, approved_at: &str, operator: &str) -> String {
    format!("hearth-ember-approval.v1\nsha256={sha256_hex}\napprovedAt={approved_at}\noperator={operator}\n")
}

/// The `hearthloom` release block from the update channel's well-known
/// doc. Cached ~1h. None when no channel is configured.
pub async fn host_release() -> Option<Value> {
    let registry = update_channel()?;
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};
    type Cached = Option<(Instant, Option<Value>)>;
    static CACHE: OnceLock<Mutex<Cached>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(None));
    if let Some((at, v)) = cache.lock().unwrap().as_ref() {
        if at.elapsed() < Duration::from_secs(3600) {
            return v.clone();
        }
    }
    let block = match http()
        .get(format!("{registry}/.well-known/hearth-registry"))
        .send()
        .await
    {
        Ok(res) if res.status().is_success() => res
            .json::<Value>()
            .await
            .ok()
            .and_then(|d| d.get("hearthloom").cloned())
            .filter(|v| !v.is_null()),
        _ => None,
    };
    *cache.lock().unwrap() = Some((Instant::now(), block.clone()));
    block
}

/// Version status for the dashboard/CLI: current vs latest, whether a
/// self-update is possible on this platform, and the download for it.
pub async fn version_info() -> Value {
    let current = env!("CARGO_PKG_VERSION");
    let block = host_release().await;
    let latest = block
        .as_ref()
        .and_then(|b| b.get("latest"))
        .and_then(|v| v.as_str())
        .map(String::from);
    let update = latest
        .as_deref()
        .map(|l| crate::plugins::version_satisfies(l, &format!(">{current}")))
        .unwrap_or(false);
    let target = crate::plugins::host_target();
    let download = block
        .as_ref()
        .and_then(|b| b.pointer(&format!("/downloads/{target}")))
        .cloned();
    let can_self_update = update && !is_cloud() && target != "unknown" && download.is_some();
    json!({
        "current": current,
        "latest": latest,
        "update_available": update,
        "min_supported": block.as_ref().and_then(|b| b.get("minSupported")).cloned(),
        "notes_url": block.as_ref().and_then(|b| b.get("notesUrl")).cloned(),
        "target": target,
        "can_self_update": can_self_update,
        // where updates come from (None = no channel configured), and
        // whether this node is a hosted instance (the dashboard words its
        // upgrade advice from this, never from the hostname)
        "channel": update_channel(),
        "hosted": is_cloud(),
        // self-update verifies a release signature only with a pinned key
        "signature_pinned": update_signing_key().is_some(),
        "download": download,
    })
}

/// The release-signing public key (base64 Ed25519) a self-update must
/// verify, from `HEARTHLOOM_UPDATE_SIGNING_KEY`. Unset: hash check only.
pub fn update_signing_key() -> Option<String> {
    std::env::var("HEARTHLOOM_UPDATE_SIGNING_KEY")
        .ok()
        .map(|k| k.trim().to_string())
        .filter(|k| !k.is_empty())
}

/// What a host release signature covers.
pub fn host_release_payload(version: &str, target: &str, sha256_hex: &str) -> String {
    format!("hearthloom-release.v1\nversion={version}\ntarget={target}\nsha256={sha256_hex}\n")
}

pub fn verify_ed25519(pubkey_b64: &str, payload: &str, sig_b64: &str) -> Result<()> {
    use base64::Engine;
    use ed25519_dalek::{Signature, Verifier, VerifyingKey};
    let engine = base64::engine::general_purpose::STANDARD;
    let key_bytes: [u8; 32] = engine
        .decode(pubkey_b64)
        .context("bad public key encoding")?
        .try_into()
        .map_err(|_| anyhow!("public key isn't 32 bytes"))?;
    let sig_bytes: [u8; 64] = engine
        .decode(sig_b64)
        .context("bad signature encoding")?
        .try_into()
        .map_err(|_| anyhow!("signature isn't 64 bytes"))?;
    VerifyingKey::from_bytes(&key_bytes)?
        .verify(payload.as_bytes(), &Signature::from_bytes(&sig_bytes))
        .map_err(|_| anyhow!("signature does not match the payload"))
}

/// A release version as the registry names it (e.g. `0.7.1`,
/// `1.0.0-rc.1+build.5`): 1-64 chars of [0-9A-Za-z.+-], no "..".
fn valid_version(version: &str) -> bool {
    !version.is_empty()
        && version.len() <= 64
        && !version.contains("..")
        && version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '+' | '-'))
}

#[cfg(test)]
mod tests {
    use super::valid_version;
    use crate::plugins::valid_ember_name;

    #[test]
    fn test_a_release_verifies_only_under_a_key_in_good_standing() {
        use serde_json::json;
        let doc = json!({
            "keys": [{"keyId": "ed25519:active", "publicKey": "A"}],
            "retiredKeys": [
                {"keyId": "ed25519:old", "publicKey": "O", "retiredAt": "2026-06-01T00:00:00Z"},
                {"keyId": "ed25519:undated", "publicKey": "U"}
            ],
            "revokedKeys": [
                {"keyId": "ed25519:stolen", "publicKey": "S", "reason": "leaked"},
                {"keyId": "ed25519:active2", "publicKey": "A2"}
            ]
        });
        let key = |id: &str, at: Option<&str>| super::publisher_key(&doc, "p", id, at);
        assert_eq!(key("ed25519:active", None).unwrap(), "A");
        // retired after the release: still good; before it: not
        assert_eq!(
            key("ed25519:old", Some("2026-05-01T00:00:00Z")).unwrap(),
            "O"
        );
        assert!(key("ed25519:old", Some("2026-07-01T00:00:00Z")).is_err());
        assert!(key("ed25519:old", None).is_err());
        assert!(key("ed25519:undated", Some("2026-05-01T00:00:00Z")).is_err());
        let revoked = key("ed25519:stolen", None).unwrap_err().to_string();
        assert!(
            revoked.contains("revoked") && revoked.contains("leaked"),
            "{revoked}"
        );
        assert!(key("ed25519:unknown", None).is_err());
        // a revoked key wins over any list that also names it
        let both = json!({"keys": [{"keyId": "k", "publicKey": "K"}],
                          "revokedKeys": [{"keyId": "k", "publicKey": "K"}]});
        assert!(super::publisher_key(&both, "p", "k", None).is_err());
    }

    #[test]
    fn test_every_node_filters_the_index_itself() {
        use serde_json::json;
        let e = json!({"name": "hpresence", "displayName": "Presence",
                       "description": "Which app you're in", "cloudEligible": false});
        assert!(super::index_entry_matches(&e, "", false));
        assert!(super::index_entry_matches(&e, "PRES", false));
        assert!(super::index_entry_matches(&e, "app you", false));
        assert!(!super::index_entry_matches(&e, "tesla", false));
        // a hosted node sees only what's approved for hosted instances
        assert!(!super::index_entry_matches(&e, "", true));
        let hosted = json!({"name": "x", "cloudEligible": true});
        assert!(super::index_entry_matches(&hosted, "", true));
    }

    #[test]
    fn test_a_package_must_ask_for_what_its_release_signed() {
        let manifest = |v: &str, scopes: &[&str]| crate::plugins::Manifest {
            version: v.into(),
            scopes: scopes.iter().map(|s| s.to_string()).collect(),
            ..serde_json::from_value(
                serde_json::json!({"protocol": 1, "name": "x", "version": "0"}),
            )
            .unwrap()
        };
        let signed = vec!["ingest".to_string(), "notify".to_string()];
        assert!(super::matches_signed_release(
            &manifest("1.0.0", &["notify", "ingest"]),
            "1.0.0",
            &signed
        )
        .is_ok());
        assert!(super::matches_signed_release(
            &manifest("1.0.0", &["ingest", "notify", "read"]),
            "1.0.0",
            &signed
        )
        .is_err());
        assert!(
            super::matches_signed_release(&manifest("1.0.0", &["ingest"]), "1.0.0", &signed)
                .is_err()
        );
        assert!(super::matches_signed_release(
            &manifest("1.0.1", &["ingest", "notify"]),
            "1.0.0",
            &signed
        )
        .is_err());
    }

    #[test]
    fn test_only_plain_names_and_versions_reach_a_registry_url() {
        for ok in ["0.7.1", "1.0.0-rc.1+build.5", "2"] {
            assert!(valid_version(ok), "{ok}");
        }
        for bad in ["", "../x", "0.1/../../admin", "1.0 ", "a?b", "1..2"] {
            assert!(!valid_version(bad), "{bad:?}");
        }
        assert!(valid_ember_name("hpresence") && valid_ember_name("h-tesla2"));
        for bad in ["", "-x", "../x", "a/b", "Caps", "x?y=1"] {
            assert!(!valid_ember_name(bad), "{bad:?}");
        }
    }
}
