//! Whose approvals a node believes (docs/registry-protocol.md §4). A
//! registry's discovery document names the key its v1 approvals are signed
//! with, and whoever controls the registry's address controls that
//! document — so the key alone proves nothing. A node believes it only
//! when it is pinned:
//!
//! - **the public registry** (`public`): its root key fingerprints ship in
//!   the binary (`hearthloom_core::registry::PUBLIC_ROOT_KEYS`); the
//!   registry's `keys.json` must be signed by one of them (or by a root an
//!   earlier verified `keys.json` added), must not have expired or gone
//!   back in version, and must list the discovery key as an approval key;
//! - **any other registry**: `HEARTHLOOM_REGISTRY_KEY` (a public key or its
//!   fingerprint) pins the approval key of the configured ember registry —
//!   hosted images set it. Without it the discovery key is used as before,
//!   and the consent screen says the key isn't pinned.
//!
//! Pure checks here; `registry_client` fetches. What a node learned (roots
//! added by a verified `keys.json`, the highest version seen) is kept in
//! `consolidation_state`, node-local.

use anyhow::{anyhow, bail, Result};
use serde_json::Value;

/// The line a signed registry file's signatures cover, before its type and
/// payload.
pub const SIGNED_PREFIX: &str = "hearth-registry-signed.v1";

pub const KEYS_TYPE: &str = "hearth-registry-keys.v1";
pub const SNAPSHOT_TYPE: &str = "hearth-registry-snapshot.v1";
pub const REVOCATIONS_TYPE: &str = "hearth-registry-revocations.v1";

/// The setting that pins another registry's approval key.
pub const REGISTRY_KEY_SETTING: &str = "HEARTHLOOM_REGISTRY_KEY";

/// The bytes a signed registry file's signatures cover.
pub fn signed_message(kind: &str, payload: &str) -> String {
    format!("{SIGNED_PREFIX}\n{kind}\n{payload}")
}

/// A signed registry file (`{payload, signatures}`) of `kind`, checked
/// against `keys` (base64 public keys): a signature by any of them over the
/// payload verifies, and the payload parses as JSON whose own `type` is
/// `kind`. The payload is never read before its signature is checked.
pub fn verify_envelope(doc: &Value, kind: &str, keys: &[String]) -> Result<Value> {
    let payload = doc
        .get("payload")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow!("the {kind} file has no payload"))?;
    let message = signed_message(kind, payload);
    let signatures = doc
        .get("signatures")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let signed = signatures.iter().any(|s| {
        let sig = s.get("sig").and_then(|v| v.as_str()).unwrap_or("");
        keys.iter()
            .any(|k| crate::registry_client::verify_ed25519(k, &message, sig).is_ok())
    });
    if !signed {
        bail!("the {kind} file isn't signed by a key this node trusts");
    }
    let parsed: Value = serde_json::from_str(payload)
        .map_err(|_| anyhow!("the {kind} file's payload isn't JSON"))?;
    if parsed.get("type").and_then(|v| v.as_str()) != Some(kind) {
        bail!("the {kind} file's payload says it's something else");
    }
    Ok(parsed)
}

/// The public keys a list of `{keyId, publicKey}` holds.
pub fn public_keys(list: Option<&Value>) -> Vec<String> {
    list.and_then(|v| v.as_array())
        .map(|keys| {
            keys.iter()
                .filter_map(|k| k.get("publicKey").and_then(|v| v.as_str()))
                .filter(|k| crate::registry_client::key_fingerprint(k).is_some())
                .map(String::from)
                .collect()
        })
        .unwrap_or_default()
}

/// A registry's verified key list.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RegistryKeys {
    pub version: u64,
    pub root: Vec<String>,
    pub approval: Vec<String>,
    pub snapshot: Vec<String>,
}

/// The root keys a node trusts for a registry: fingerprints built into
/// the binary, and the root public keys the last verified key list named
/// (each verified list replaces them, so a root a list drops stops
/// counting — the built-in ones stay until a new release).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Roots {
    pub fingerprints: Vec<String>,
    pub keys: Vec<String>,
}

impl Roots {
    pub fn is_empty(&self) -> bool {
        self.fingerprints.is_empty() && self.keys.is_empty()
    }

    /// Is this public key one of them?
    pub fn trusts(&self, key: &str) -> bool {
        let Some(fp) = crate::registry_client::key_fingerprint(key) else {
            return false;
        };
        self.fingerprints.iter().any(|t| t == &fp)
            || self
                .keys
                .iter()
                .any(|k| crate::registry_client::key_fingerprint(k).as_deref() == Some(fp.as_str()))
    }
}

/// Is `key` among `list`, compared by fingerprint (one key, any spelling)?
pub fn key_in(key: &str, list: &[String]) -> bool {
    let Some(fp) = crate::registry_client::key_fingerprint(key) else {
        return false;
    };
    list.iter()
        .any(|k| crate::registry_client::key_fingerprint(k).as_deref() == Some(fp.as_str()))
}

/// Check a `keys.json` against the roots this node trusts (fingerprints):
/// signed by one of them, of the registry at `registry` (when it says),
/// not expired at `now`, and not older than `last_version`. Its own root
/// list names the candidate keys; only those whose fingerprint is trusted
/// can sign it.
pub fn verify_keys(
    doc: &Value,
    roots: &Roots,
    registry: &str,
    last_version: Option<u64>,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<RegistryKeys> {
    // the candidates — the list's own roots, read unverified only to find
    // the trusted ones, and the roots the last verified list named (so a
    // list signed by an outgoing root that no longer names it verifies)
    let unverified: Value = doc
        .get("payload")
        .and_then(|v| v.as_str())
        .and_then(|p| serde_json::from_str(p).ok())
        .unwrap_or_default();
    let mut candidates: Vec<String> = public_keys(unverified.get("root"));
    // an outgoing root signs its own replacement, named under retiredRoot:
    // good for checking this list's signature, never kept as a root
    candidates.extend(public_keys(unverified.get("retiredRoot")));
    candidates.extend(roots.keys.iter().cloned());
    candidates.retain(|k| roots.trusts(k));
    candidates.sort();
    candidates.dedup();
    if candidates.is_empty() {
        bail!("the registry's key list names no root key this node trusts");
    }
    let payload = verify_envelope(doc, KEYS_TYPE, &candidates)?;
    if let Some(named) = payload.get("registry").and_then(|v| v.as_str()) {
        if !hearthloom_core::registry::same_registry(named, registry) {
            bail!("the registry's key list is for {named}, not {registry}");
        }
    }
    let expires = payload
        .get("expires")
        .and_then(|v| v.as_str())
        .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
        .ok_or_else(|| anyhow!("the registry's key list has no expiry"))?;
    if expires < now {
        bail!("the registry's key list expired at {expires}");
    }
    let version = payload
        .get("version")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| anyhow!("the registry's key list has no version"))?;
    if let Some(last) = last_version {
        if version < last {
            bail!("the registry's key list went back from version {last} to {version}");
        }
    }
    Ok(RegistryKeys {
        version,
        root: public_keys(payload.get("root")),
        approval: public_keys(payload.get("approval")),
        snapshot: public_keys(payload.get("snapshot")),
    })
}

/// Is `key` (base64) the one `pin` names (a public key or its
/// fingerprint)?
pub fn matches_pin(key: &str, pin: &str) -> bool {
    let pin = pin.trim();
    match (
        crate::registry_client::key_fingerprint(key),
        crate::registry_client::key_fingerprint(pin),
    ) {
        (Some(fp), Some(pinned)) => fp == pinned,
        (Some(fp), None) => fp == pin,
        _ => false,
    }
}

/// The approval-key pin for the configured ember registry, if set.
pub fn configured_pin() -> Option<String> {
    std::env::var(REGISTRY_KEY_SETTING)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// How a registry's approval key was settled.
#[derive(Debug, Clone, PartialEq)]
pub enum KeyStanding {
    /// Verified through a pinned root (`keys.json`).
    PinnedRoot(RegistryKeys),
    /// Matches `HEARTHLOOM_REGISTRY_KEY`.
    PinnedKey,
    /// Not pinned: the discovery document's word only.
    Unpinned,
    /// Pinned, and the registry's key doesn't match: its approvals count
    /// for nothing.
    Refused(String),
}

impl KeyStanding {
    /// The approval key to verify v1 countersignatures with, if any.
    pub fn approval_key<'a>(&self, discovered: Option<&'a str>) -> Option<&'a str> {
        match self {
            KeyStanding::PinnedRoot(_) | KeyStanding::PinnedKey | KeyStanding::Unpinned => {
                discovered
            }
            KeyStanding::Refused(_) => None,
        }
    }

    /// What the consent screen says about it, when anything.
    pub fn note(&self) -> Option<String> {
        match self {
            KeyStanding::PinnedRoot(_) | KeyStanding::PinnedKey => None,
            KeyStanding::Unpinned => Some(
                "this registry's approval key isn't pinned on this node (set HEARTHLOOM_REGISTRY_KEY): its approvals are only as good as its address".into(),
            ),
            KeyStanding::Refused(why) => Some(format!(
                "this registry's approvals don't count here: {why}"
            )),
        }
    }

    pub fn pinned(&self) -> bool {
        matches!(self, KeyStanding::PinnedRoot(_) | KeyStanding::PinnedKey)
    }
}

/// Settle a registry's approval key. `keys_doc` is its fetched `keys.json`
/// (None when discovery names none, or it couldn't be fetched);
/// `trusted_roots` the root fingerprints this node trusts for it (empty for
/// a registry with no pinned root; `requires_root` for the public registry,
/// which counts for nothing without one); `pin` the configured
/// approval-key pin.
#[allow(clippy::too_many_arguments)]
pub fn settle(
    registry: &str,
    discovered: Option<&str>,
    keys_doc: Option<&Value>,
    requires_root: bool,
    roots: &Roots,
    last_version: Option<u64>,
    pin: Option<&str>,
    now: chrono::DateTime<chrono::Utc>,
) -> KeyStanding {
    if requires_root && roots.is_empty() {
        return KeyStanding::Refused("this build knows no root key for it".into());
    }
    if requires_root || !roots.is_empty() {
        let Some(doc) = keys_doc else {
            return KeyStanding::Refused("it publishes no key list signed by its root key".into());
        };
        return match verify_keys(doc, roots, registry, last_version, now) {
            Err(e) => KeyStanding::Refused(format!("{e:#}")),
            Ok(keys) => match discovered {
                Some(k) if key_in(k, &keys.approval) => KeyStanding::PinnedRoot(keys),
                Some(_) => KeyStanding::Refused(
                    "the key it approves with isn't one its root key lists".into(),
                ),
                None => KeyStanding::PinnedRoot(keys),
            },
        };
    }
    if let Some(pin) = pin {
        return match discovered {
            Some(k) if matches_pin(k, pin) => KeyStanding::PinnedKey,
            Some(_) => KeyStanding::Refused(
                "the key it approves with isn't the one HEARTHLOOM_REGISTRY_KEY pins".into(),
            ),
            None => KeyStanding::PinnedKey,
        };
    }
    KeyStanding::Unpinned
}

/// The roots a node trusts for `registry`: for the public registry, the
/// root keys its last verified list named (`known`) — or, before it has
/// verified one, the built-in fingerprints. Once a list is verified the
/// built-in ones no longer count by themselves: after a rotation, whoever
/// holds the old root can't bring it back; for any other registry, none.
pub fn trusted_roots(registry: &str, known: &[String]) -> Roots {
    if !hearthloom_core::registry::is_public(registry) {
        return Roots::default();
    }
    roots_from(hearthloom_core::registry::PUBLIC_ROOT_KEYS, known)
}

/// `trusted_roots` for given built-in fingerprints.
pub fn roots_from(built_in: &[&str], known: &[String]) -> Roots {
    if known.is_empty() {
        Roots {
            fingerprints: built_in.iter().map(|s| s.to_string()).collect(),
            keys: Vec::new(),
        }
    } else {
        Roots {
            fingerprints: Vec::new(),
            keys: known.to_vec(),
        }
    }
}

/* ————— approval v2, snapshot, revocations (protocol §3.4, §4.2, §4.3) ————— */

/// The v2 approval payload (`hearth-ember-approval.v2`): frozen.
#[allow(clippy::too_many_arguments)]
pub fn approval_v2_payload(
    name: &str,
    version: &str,
    sha256: &str,
    publisher: &str,
    publisher_key: &str,
    class: &str,
    audience: &str,
    reviewed: &str,
    approved_at: &str,
    approver: &str,
) -> String {
    format!(
        "hearth-ember-approval.v2\nname={name}\nversion={version}\nsha256={sha256}\npublisher={publisher}\npublisherKey={publisher_key}\nclass={class}\naudience={audience}\nreviewed={reviewed}\napprovedAt={approved_at}\napprover={approver}\n"
    )
}

/// What a version record's v2 approvals say, once checked.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Approvals {
    /// The record carries v2 approvals at all (the registry publishes them).
    pub present: bool,
    /// A valid `audience=public` approval: `Some(true)` when a person
    /// reviewed this version (`reviewed=human`), `Some(false)` when not.
    pub public: Option<bool>,
    /// A valid `audience=hosted` approval of this exact version.
    pub hosted: bool,
}

/// Check a version record's `approvals` against what this node verified
/// itself: the package's sha256, the fingerprint of the key the release
/// verified under, and its publisher. `public_keys` sign public approvals
/// (a registry's approval keys), `hosted_keys` hosted ones (the hosted
/// provider's key). An approval that doesn't verify is ignored.
pub fn check_approvals(
    record: &Value,
    sha256: &str,
    publisher_key: &str,
    public_keys: &[String],
    hosted_keys: &[String],
) -> Approvals {
    let list = record
        .get("approvals")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let mut out = Approvals {
        present: !list.is_empty(),
        ..Approvals::default()
    };
    let field = |v: &Value, k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
    let name = field(record, "name");
    let version = field(record, "version");
    let publisher = field(record, "publisher");
    for a in &list {
        let (class, audience, reviewed) = (
            field(a, "class"),
            field(a, "audience"),
            field(a, "reviewed"),
        );
        if !matches!(class.as_str(), "text" | "code")
            || !matches!(audience.as_str(), "public" | "hosted")
            || !matches!(reviewed.as_str(), "human" | "auto")
        {
            continue;
        }
        let payload = approval_v2_payload(
            &name,
            &version,
            sha256,
            &publisher,
            publisher_key,
            &class,
            &audience,
            &reviewed,
            &field(a, "approvedAt"),
            &field(a, "approver"),
        );
        let keys = if audience == "public" {
            public_keys
        } else {
            hosted_keys
        };
        let sig = field(a, "sig");
        if !keys
            .iter()
            .any(|k| crate::registry_client::verify_ed25519(k, &payload, &sig).is_ok())
        {
            continue;
        }
        if audience == "public" {
            out.public = Some(out.public.unwrap_or(false) || reviewed == "human");
        } else {
            out.hosted = true;
        }
    }
    out
}

/// A verified snapshot: the files it vouches for, by read-API path.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Snapshot {
    pub version: u64,
    pub files: std::collections::HashMap<String, String>,
}

impl Snapshot {
    /// Does `bytes`, read from `path` (relative to the read API's base),
    /// match what the snapshot says is served there?
    pub fn vouches(&self, path: &str, bytes: &[u8]) -> Result<()> {
        use sha2::{Digest, Sha256};
        let path = path.trim_start_matches('/');
        let want = self
            .files
            .get(path)
            .ok_or_else(|| anyhow!("the registry's snapshot doesn't list {path}"))?;
        let got = format!("{:x}", Sha256::digest(bytes));
        if &got != want {
            bail!("{path} isn't what the registry's snapshot says it serves");
        }
        Ok(())
    }
}

/// Check a `snapshot.json`: signed by a snapshot key, of this registry, not
/// expired, not older than the last one seen.
pub fn verify_snapshot(
    doc: &Value,
    snapshot_keys: &[String],
    registry: &str,
    last_version: Option<u64>,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<Snapshot> {
    let payload = verify_envelope(doc, SNAPSHOT_TYPE, snapshot_keys)?;
    if let Some(named) = payload.get("registry").and_then(|v| v.as_str()) {
        if !hearthloom_core::registry::same_registry(named, registry) {
            bail!("the registry's snapshot is for {named}, not {registry}");
        }
    }
    let expires = payload
        .get("expires")
        .and_then(|v| v.as_str())
        .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
        .ok_or_else(|| anyhow!("the registry's snapshot has no expiry"))?;
    if expires < now {
        bail!("the registry's snapshot expired at {expires}: it may be holding back newer files");
    }
    let version = payload
        .get("version")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| anyhow!("the registry's snapshot has no version"))?;
    if let Some(last) = last_version {
        if version < last {
            bail!("the registry's snapshot went back from version {last} to {version}");
        }
    }
    let files = payload
        .get("files")
        .and_then(|v| v.as_object())
        .map(|m| {
            m.iter()
                .filter_map(|(k, v)| v.as_str().map(|h| (k.clone(), h.to_string())))
                .collect()
        })
        .unwrap_or_default();
    Ok(Snapshot { version, files })
}

/// One removal a registry published.
#[derive(Debug, Clone, PartialEq)]
pub struct Removal {
    pub name: String,
    /// A version, or `*` for every version.
    pub version: String,
    pub sha256: Option<String>,
    /// `yanked` (don't install it) | `blocked` (also switch installed copies off).
    pub action: String,
    pub reason: String,
    pub at: String,
}

/// A verified removals list.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Revocations {
    pub version: u64,
    pub entries: Vec<Removal>,
    /// `(publisher, fingerprint)` of keys the registry revoked.
    pub revoked_keys: Vec<(String, String)>,
}

impl Revocations {
    /// The removal that covers this version (and these bytes, when known):
    /// a `blocked` entry wins over a `yanked` one.
    pub fn covering(&self, name: &str, version: &str, sha256: Option<&str>) -> Option<&Removal> {
        let mut found: Option<&Removal> = None;
        for e in &self.entries {
            let version_matches = e.version == "*" || e.version == version;
            let bytes_match = match (&e.sha256, sha256) {
                (Some(want), Some(got)) => want == got,
                (Some(_), None) => true, // can't tell: the entry stands
                (None, _) => true,
            };
            if e.name == name
                && version_matches
                && bytes_match
                && found.is_none_or(|f| f.action != "blocked")
            {
                found = Some(e);
            }
        }
        found
    }

    /// Did the registry revoke this publisher key?
    pub fn key_revoked(&self, publisher: &str, fingerprint: &str) -> bool {
        self.revoked_keys
            .iter()
            .any(|(p, f)| p == publisher && f == fingerprint)
    }
}

/// Check a `revocations.json`: signed by one of `keys`, of this registry.
pub fn verify_revocations(doc: &Value, keys: &[String], registry: &str) -> Result<Revocations> {
    let payload = verify_envelope(doc, REVOCATIONS_TYPE, keys)?;
    if let Some(named) = payload.get("registry").and_then(|v| v.as_str()) {
        if !hearthloom_core::registry::same_registry(named, registry) {
            bail!("the registry's removals are for {named}, not {registry}");
        }
    }
    let field = |v: &Value, k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
    let entries = payload
        .get("entries")
        .and_then(|v| v.as_array())
        .map(|list| {
            list.iter()
                .filter_map(|e| {
                    let action = field(e, "action");
                    let name = field(e, "name");
                    (matches!(action.as_str(), "yanked" | "blocked") && !name.is_empty()).then(
                        || Removal {
                            name,
                            version: Some(field(e, "version"))
                                .filter(|v| !v.is_empty())
                                .unwrap_or_else(|| "*".into()),
                            sha256: e.get("sha256").and_then(|v| v.as_str()).map(String::from),
                            action,
                            reason: field(e, "reason"),
                            at: field(e, "at"),
                        },
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    let revoked_keys = payload
        .get("revokedKeys")
        .and_then(|v| v.as_array())
        .map(|list| {
            list.iter()
                .map(|k| (field(k, "publisher"), field(k, "fingerprint")))
                .filter(|(p, f)| !p.is_empty() && !f.is_empty())
                .collect()
        })
        .unwrap_or_default();
    Ok(Revocations {
        version: payload.get("version").and_then(|v| v.as_u64()).unwrap_or(0),
        entries,
        revoked_keys,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;
    use ed25519_dalek::{Signer, SigningKey};
    use serde_json::json;

    fn key(seed: u8) -> (SigningKey, String, String) {
        let sk = SigningKey::from_bytes(&[seed; 32]);
        let public =
            base64::engine::general_purpose::STANDARD.encode(sk.verifying_key().to_bytes());
        let fp = crate::registry_client::key_fingerprint(&public).unwrap();
        (sk, public, fp)
    }

    fn sign(kind: &str, payload: &Value, by: &[&SigningKey]) -> Value {
        let text = payload.to_string();
        let message = signed_message(kind, &text);
        json!({
            "payload": text,
            "signatures": by.iter().map(|sk| json!({
                "keyId": "x",
                "sig": base64::engine::general_purpose::STANDARD.encode(sk.sign(message.as_bytes()).to_bytes())
            })).collect::<Vec<_>>()
        })
    }

    fn keys_doc(root: &[&str], approval: &str, version: u64, expires: &str) -> Value {
        json!({
            "type": KEYS_TYPE, "registry": "https://r.example", "version": version,
            "issuedAt": "2026-12-01T00:00:00Z", "expires": expires,
            "root": root.iter().map(|k| json!({"keyId": "r", "publicKey": k})).collect::<Vec<_>>(),
            "approval": [{"keyId": "a", "publicKey": approval}],
            "snapshot": [],
        })
    }

    fn fps(list: &[String]) -> Roots {
        Roots {
            fingerprints: list.to_vec(),
            keys: vec![],
        }
    }

    fn now() -> chrono::DateTime<chrono::Utc> {
        "2026-12-02T00:00:00Z".parse().unwrap()
    }

    #[test]
    fn test_a_signed_file_reads_only_under_a_trusted_key_and_its_own_type() {
        let (sk, public, _) = key(1);
        let (other, other_public, _) = key(2);
        let doc = sign(
            REVOCATIONS_TYPE,
            &json!({"type": REVOCATIONS_TYPE, "entries": []}),
            &[&sk],
        );
        assert!(verify_envelope(&doc, REVOCATIONS_TYPE, std::slice::from_ref(&public)).is_ok());
        assert!(verify_envelope(&doc, REVOCATIONS_TYPE, &[other_public]).is_err());
        // a signature for one kind never reads as another
        assert!(verify_envelope(&doc, SNAPSHOT_TYPE, std::slice::from_ref(&public)).is_err());
        let lying = sign(SNAPSHOT_TYPE, &json!({"type": REVOCATIONS_TYPE}), &[&sk]);
        assert!(verify_envelope(&lying, SNAPSHOT_TYPE, std::slice::from_ref(&public)).is_err());
        // a changed payload breaks the signature
        let mut tampered = doc.clone();
        tampered["payload"] = json!(json!({"type": REVOCATIONS_TYPE, "entries": [1]}).to_string());
        assert!(verify_envelope(&tampered, REVOCATIONS_TYPE, &[public]).is_err());
        let _ = other;
    }

    #[test]
    fn test_the_key_list_must_come_from_a_pinned_root() {
        let (root, root_pub, root_fp) = key(1);
        let (_, approval_pub, _) = key(3);
        let (impostor, impostor_pub, _) = key(4);
        let good = sign(
            KEYS_TYPE,
            &keys_doc(&[&root_pub], &approval_pub, 2, "2027-01-01T00:00:00Z"),
            &[&root],
        );
        let keys = verify_keys(
            &good,
            &fps(std::slice::from_ref(&root_fp)),
            "https://r.example",
            Some(1),
            now(),
        )
        .unwrap();
        assert_eq!(keys.approval, vec![approval_pub.clone()]);
        // an impostor listing itself as root signs nothing that counts
        let forged = sign(
            KEYS_TYPE,
            &keys_doc(
                &[&impostor_pub, &root_pub],
                &impostor_pub,
                9,
                "2027-01-01T00:00:00Z",
            ),
            &[&impostor],
        );
        assert!(verify_keys(
            &forged,
            &fps(std::slice::from_ref(&root_fp)),
            "https://r.example",
            None,
            now()
        )
        .is_err());
        // expired, gone back, or for another registry: refused
        let old = sign(
            KEYS_TYPE,
            &keys_doc(&[&root_pub], &approval_pub, 2, "2026-12-01T12:00:00Z"),
            &[&root],
        );
        assert!(verify_keys(
            &old,
            &fps(std::slice::from_ref(&root_fp)),
            "https://r.example",
            None,
            now()
        )
        .is_err());
        assert!(verify_keys(
            &good,
            &fps(std::slice::from_ref(&root_fp)),
            "https://r.example",
            Some(3),
            now()
        )
        .is_err());
        assert!(verify_keys(
            &good,
            &fps(&[root_fp]),
            "https://other.example",
            None,
            now()
        )
        .is_err());
    }

    #[test]
    fn test_settling_a_registrys_key() {
        let (root, root_pub, root_fp) = key(1);
        let (_, approval_pub, approval_fp) = key(3);
        let (_, other_pub, _) = key(5);
        let doc = sign(
            KEYS_TYPE,
            &keys_doc(&[&root_pub], &approval_pub, 1, "2027-01-01T00:00:00Z"),
            &[&root],
        );
        let roots = fps(&[root_fp]);
        let r = "https://r.example";
        // pinned root: the discovery key must be one the root lists
        assert!(matches!(
            settle(
                r,
                Some(&approval_pub),
                Some(&doc),
                true,
                &roots,
                None,
                None,
                now()
            ),
            KeyStanding::PinnedRoot(_)
        ));
        let refused = settle(
            r,
            Some(&other_pub),
            Some(&doc),
            true,
            &roots,
            None,
            None,
            now(),
        );
        assert!(matches!(refused, KeyStanding::Refused(_)));
        assert_eq!(refused.approval_key(Some(&other_pub)), None);
        assert!(matches!(
            settle(
                r,
                Some(&approval_pub),
                None,
                true,
                &roots,
                None,
                None,
                now()
            ),
            KeyStanding::Refused(_)
        ));
        // a pinned key, by public key or fingerprint
        assert_eq!(
            settle(
                r,
                Some(&approval_pub),
                None,
                false,
                &Roots::default(),
                None,
                Some(&approval_fp),
                now()
            ),
            KeyStanding::PinnedKey
        );
        assert_eq!(
            settle(
                r,
                Some(&approval_pub),
                None,
                false,
                &Roots::default(),
                None,
                Some(&approval_pub),
                now()
            ),
            KeyStanding::PinnedKey
        );
        assert!(matches!(
            settle(
                r,
                Some(&other_pub),
                None,
                false,
                &Roots::default(),
                None,
                Some(&approval_fp),
                now()
            ),
            KeyStanding::Refused(_)
        ));
        // nothing pinned: as before, said plainly
        let unpinned = settle(
            r,
            Some(&approval_pub),
            None,
            false,
            &Roots::default(),
            None,
            None,
            now(),
        );
        // the public registry with no root known counts for nothing
        assert!(matches!(
            settle(
                r,
                Some(&approval_pub),
                None,
                true,
                &Roots::default(),
                None,
                None,
                now()
            ),
            KeyStanding::Refused(_)
        ));
        assert_eq!(unpinned, KeyStanding::Unpinned);
        assert!(unpinned.note().is_some());
        assert_eq!(
            unpinned.approval_key(Some(&approval_pub)),
            Some(approval_pub.as_str())
        );
    }

    #[test]
    fn test_a_v2_approval_counts_only_for_these_bytes_and_this_signer() {
        let (approver, approver_pub, _) = key(3);
        let (hosted, hosted_pub, _) = key(6);
        let sign_approval = |sk: &SigningKey,
                             audience: &str,
                             reviewed: &str,
                             sha: &str,
                             fp: &str| {
            let payload = approval_v2_payload(
                "x",
                "1.0.0",
                sha,
                "p",
                fp,
                "text",
                audience,
                reviewed,
                "2026-12-01T00:00:00Z",
                "jon",
            );
            json!({"alg": "ed25519", "keyId": "a", "class": "text", "audience": audience,
                   "reviewed": reviewed, "approvedAt": "2026-12-01T00:00:00Z", "approver": "jon",
                   "sig": base64::engine::general_purpose::STANDARD.encode(sk.sign(payload.as_bytes()).to_bytes())})
        };
        let record = |approvals: Vec<Value>| json!({"name": "x", "version": "1.0.0", "publisher": "p", "approvals": approvals});
        let keys = (vec![approver_pub.clone()], vec![hosted_pub.clone()]);
        let r = record(vec![
            sign_approval(&approver, "public", "human", "aa", "ed25519:fp"),
            sign_approval(&hosted, "hosted", "human", "aa", "ed25519:fp"),
        ]);
        let a = check_approvals(&r, "aa", "ed25519:fp", &keys.0, &keys.1);
        assert_eq!(
            a,
            Approvals {
                present: true,
                public: Some(true),
                hosted: true
            }
        );
        // other bytes, another signer's key, or a key in the wrong role: nothing
        assert_eq!(
            check_approvals(&r, "bb", "ed25519:fp", &keys.0, &keys.1).public,
            None
        );
        assert_eq!(
            check_approvals(&r, "aa", "ed25519:other", &keys.0, &keys.1).public,
            None
        );
        let swapped = check_approvals(&r, "aa", "ed25519:fp", &keys.1, &keys.0);
        assert_eq!((swapped.public, swapped.hosted), (None, false));
        // an automatic approval is an approval, not a review
        let auto = record(vec![sign_approval(
            &approver,
            "public",
            "auto",
            "aa",
            "ed25519:fp",
        )]);
        assert_eq!(
            check_approvals(&auto, "aa", "ed25519:fp", &keys.0, &keys.1).public,
            Some(false)
        );
        assert!(!check_approvals(&json!({}), "aa", "fp", &keys.0, &keys.1).present);
    }

    #[test]
    fn test_a_snapshot_vouches_for_exact_bytes_and_never_goes_back() {
        use sha2::{Digest, Sha256};
        let (sk, public, _) = key(7);
        let file = br#"{"ember": {}}"#;
        let snap = |version: u64, expires: &str| {
            sign(
                SNAPSHOT_TYPE,
                &json!({
            "type": SNAPSHOT_TYPE, "registry": "https://r.example", "version": version,
            "issuedAt": "2026-12-01T00:00:00Z", "expires": expires,
            "files": {"embers/x": format!("{:x}", Sha256::digest(file))}}),
                &[&sk],
            )
        };
        let s = verify_snapshot(
            &snap(5, "2026-12-08T00:00:00Z"),
            std::slice::from_ref(&public),
            "https://r.example",
            Some(4),
            now(),
        )
        .unwrap();
        assert!(s.vouches("embers/x", file).is_ok());
        assert!(s.vouches("/embers/x", file).is_ok());
        assert!(s.vouches("embers/x", b"tampered").is_err());
        assert!(s.vouches("embers/y", file).is_err());
        assert!(verify_snapshot(
            &snap(5, "2026-12-01T12:00:00Z"),
            std::slice::from_ref(&public),
            "https://r.example",
            None,
            now()
        )
        .is_err());
        assert!(verify_snapshot(
            &snap(3, "2026-12-08T00:00:00Z"),
            std::slice::from_ref(&public),
            "https://r.example",
            Some(4),
            now()
        )
        .is_err());
        assert!(verify_snapshot(
            &snap(5, "2026-12-08T00:00:00Z"),
            std::slice::from_ref(&public),
            "https://other.example",
            None,
            now()
        )
        .is_err());
    }

    #[test]
    fn test_removals_cover_versions_bytes_and_keys() {
        let (sk, public, _) = key(8);
        let doc = sign(
            REVOCATIONS_TYPE,
            &json!({
                "type": REVOCATIONS_TYPE, "registry": "https://r.example", "version": 2, "issuedAt": "x",
                "entries": [
                    {"name": "a", "version": "1.0.0", "action": "yanked", "reason": "bug", "at": "t"},
                    {"name": "a", "version": "*", "action": "blocked", "reason": "malware", "at": "t"},
                    {"name": "b", "version": "2.0.0", "sha256": "cc", "action": "blocked", "reason": "r", "at": "t"},
                    {"name": "c", "version": "1.0.0", "action": "deleted", "reason": "not an action", "at": "t"}
                ],
                "revokedKeys": [{"publisher": "p", "fingerprint": "ed25519:k", "reason": "lost", "at": "t"}]
            }),
            &[&sk],
        );
        let r =
            verify_revocations(&doc, std::slice::from_ref(&public), "https://r.example").unwrap();
        assert_eq!(
            r.covering("a", "1.0.0", None).map(|e| e.action.as_str()),
            Some("blocked")
        );
        assert_eq!(
            r.covering("a", "9.9.9", None).map(|e| e.reason.as_str()),
            Some("malware")
        );
        assert!(r.covering("b", "2.0.0", Some("dd")).is_none());
        assert!(r.covering("b", "2.0.0", Some("cc")).is_some());
        assert!(r.covering("b", "2.0.0", None).is_some());
        assert!(r.covering("c", "1.0.0", None).is_none());
        assert!(r.key_revoked("p", "ed25519:k") && !r.key_revoked("q", "ed25519:k"));
        let (other, other_pub, _) = key(9);
        let _ = other;
        assert!(verify_revocations(&doc, &[other_pub], "https://r.example").is_err());
    }

    #[test]
    fn test_only_the_public_registry_has_compiled_roots() {
        let (_, known, _) = key(11);
        assert!(trusted_roots("https://other.example", std::slice::from_ref(&known)).is_empty());
        let Some(address) = hearthloom_core::registry::public_registry() else {
            // no address yet: no registry has compiled roots
            assert!(hearthloom_core::registry::PUBLIC_ROOT_KEYS.is_empty());
            return;
        };
        // before a list is verified: the built-in fingerprints
        let fresh = trusted_roots(&address, &[]);
        for fp in hearthloom_core::registry::PUBLIC_ROOT_KEYS {
            assert!(crate::registry_client::is_fingerprint(fp), "{fp}");
            assert!(fresh.fingerprints.contains(&fp.to_string()));
        }
        // after: only the roots the list named
        let after = trusted_roots(&address, std::slice::from_ref(&known));
        assert!(after.trusts(&known));
        assert!(after.fingerprints.is_empty());
    }

    #[test]
    fn test_a_built_in_root_stops_counting_once_a_list_replaces_it() {
        let (old_root, old_pub, old_fp) = key(1);
        let (new_root, new_pub, _) = key(12);
        let (_, approval_pub, _) = key(3);
        let r = "https://r.example";
        let built_in = [old_fp.as_str()];
        // a fresh node trusts the built-in root, and verifies the rotation
        let mut rotated = keys_doc(&[&new_pub], &approval_pub, 2, "2027-01-01T00:00:00Z");
        rotated["retiredRoot"] = json!([{"keyId": "r", "publicKey": old_pub}]);
        let rotation = sign(KEYS_TYPE, &rotated, &[&old_root, &new_root]);
        let keys = verify_keys(&rotation, &roots_from(&built_in, &[]), r, None, now()).unwrap();
        // from then on the built-in root counts for nothing by itself
        let after = roots_from(&built_in, &keys.root);
        assert!(after.fingerprints.is_empty());
        let by_old = sign(
            KEYS_TYPE,
            &keys_doc(&[&old_pub], &approval_pub, 4, "2027-01-01T00:00:00Z"),
            &[&old_root],
        );
        assert!(verify_keys(&by_old, &after, r, Some(2), now()).is_err());
    }

    #[test]
    fn test_a_root_rotation_verifies_and_the_old_root_stops_counting() {
        let (old_root, old_pub, old_fp) = key(1);
        let (new_root, new_pub, _) = key(12);
        let (_, approval_pub, _) = key(3);
        let r = "https://r.example";
        // the rotation: a list naming only the new root, signed by the old
        // root (whose key the node knows from the last list) and the new one
        let mut rotated = keys_doc(&[&new_pub], &approval_pub, 2, "2027-01-01T00:00:00Z");
        rotated["retiredRoot"] = json!([{"keyId": "r", "publicKey": old_pub}]);
        let rotation = sign(KEYS_TYPE, &rotated, &[&old_root, &new_root]);
        let known = Roots {
            fingerprints: vec![],
            keys: vec![old_pub.clone()],
        };
        let keys = verify_keys(&rotation, &known, r, Some(1), now()).unwrap();
        assert_eq!(keys.root, vec![new_pub.clone()]);
        // so is one where only the built-in fingerprint is known
        assert!(verify_keys(&rotation, &fps(&[old_fp]), r, Some(1), now()).is_ok());
        // after it, the node knows only the new root: a list the old root
        // signs alone no longer counts
        let after = Roots {
            fingerprints: vec![],
            keys: keys.root.clone(),
        };
        let by_old = sign(
            KEYS_TYPE,
            &keys_doc(&[&old_pub], &approval_pub, 3, "2027-01-01T00:00:00Z"),
            &[&old_root],
        );
        assert!(verify_keys(&by_old, &after, r, Some(2), now()).is_err());
        // a key compared by fingerprint, whatever its spelling
        assert!(key_in(
            &format!(" {approval_pub} "),
            std::slice::from_ref(&approval_pub)
        ));
    }
}
