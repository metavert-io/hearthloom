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
/// built-in fingerprints and the root keys its last verified list named
/// (`known`); for any other, none.
pub fn trusted_roots(registry: &str, known: &[String]) -> Roots {
    if hearthloom_core::registry::is_public(registry) {
        Roots {
            fingerprints: hearthloom_core::registry::PUBLIC_ROOT_KEYS
                .iter()
                .map(|s| s.to_string())
                .collect(),
            keys: known.to_vec(),
        }
    } else {
        Roots::default()
    }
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
    fn test_only_the_public_registry_has_compiled_roots() {
        let (_, known, _) = key(11);
        assert!(trusted_roots("https://other.example", std::slice::from_ref(&known)).is_empty());
        let Some(address) = hearthloom_core::registry::public_registry() else {
            // no address yet: no registry has compiled roots
            assert!(hearthloom_core::registry::PUBLIC_ROOT_KEYS.is_empty());
            return;
        };
        let public = trusted_roots(&address, std::slice::from_ref(&known));
        assert!(public.trusts(&known));
        for fp in hearthloom_core::registry::PUBLIC_ROOT_KEYS {
            assert!(crate::registry_client::is_fingerprint(fp), "{fp}");
            assert!(public.fingerprints.contains(&fp.to_string()));
        }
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
