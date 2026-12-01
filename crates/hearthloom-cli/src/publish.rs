//! Publishing an ember to a registry: a publisher's signing key
//! (`hearthloom ember keygen`) and the release signature over a package zip
//! (`hearthloom ember sign`), in the form the registry protocol
//! (docs/registry-protocol.md §3) defines and every node verifies. The
//! private key stays in its file on the publisher's machine; nothing here
//! talks to a network.

use anyhow::{anyhow, bail, Context, Result};
use base64::Engine;
use ed25519_dalek::{Signer, SigningKey, VerifyingKey};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::Path;

const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

/// A key's registry-facing name: `ed25519:` + the first 20 characters of
/// the unpadded base64url SHA-256 of its 32 bytes.
pub fn key_id(public: &VerifyingKey) -> String {
    let digest = Sha256::digest(public.as_bytes());
    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(digest);
    format!("ed25519:{}", &b64[..20])
}

/// What a node records and compares: `ed25519:` + the first 32 hex digits
/// of the SHA-256 of the key's 32 bytes.
pub fn fingerprint(public: &VerifyingKey) -> String {
    let digest = Sha256::digest(public.as_bytes());
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    format!("ed25519:{}", &hex[..32])
}

/// The signed release payload (`hearth-ember-release.v1`): frozen, so it
/// matches the node's `registry_client::release_payload` byte for byte.
pub fn release_payload(
    name: &str,
    version: &str,
    protocol: i64,
    scopes: &[String],
    sha256_hex: &str,
    publisher: &str,
) -> String {
    // sorted, duplicates kept: the frozen format every signer and node uses
    let mut sorted = scopes.to_vec();
    sorted.sort();
    hearthloom_daemon::registry_client::release_payload(
        name, version, protocol, &sorted, sha256_hex, publisher,
    )
}

fn random_seed() -> Result<[u8; 32]> {
    use std::io::Read;
    let mut seed = [0u8; 32];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut seed))
        .context("couldn't read random bytes from /dev/urandom")?;
    Ok(seed)
}

/// Read a key file: the 32-byte seed in base64 on one line (the format
/// `keygen` writes, and older `ember-sign` keys use too).
pub fn load_key(path: &Path) -> Result<SigningKey> {
    let raw = std::fs::read_to_string(path)
        .with_context(|| format!("couldn't read the key file {}", path.display()))?;
    let seed = B64
        .decode(raw.trim())
        .map_err(|_| anyhow!("{} isn't a key file (base64 of 32 bytes)", path.display()))?;
    let seed: [u8; 32] = seed
        .try_into()
        .map_err(|_| anyhow!("{} isn't a key file (base64 of 32 bytes)", path.display()))?;
    Ok(SigningKey::from_bytes(&seed))
}

/// `hearthloom ember keygen`: write a new key's seed to `out` (only its
/// owner may read it; an existing file is never replaced) and print the
/// public key to register.
pub fn keygen(out: &Path, as_json: bool) -> Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    let key = SigningKey::from_bytes(&random_seed()?);
    if let Some(parent) = out.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)
            .with_context(|| format!("couldn't make {}", parent.display()))?;
    }
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(out)
        .with_context(|| {
            format!(
                "couldn't create {} (it may already exist: a key file is never replaced)",
                out.display()
            )
        })?;
    file.write_all(format!("{}\n", B64.encode(key.to_bytes())).as_bytes())?;
    let public = key.verifying_key();
    let info = json!({
        "key_file": out.display().to_string(),
        "public_key": B64.encode(public.as_bytes()),
        "key_id": key_id(&public),
        "fingerprint": fingerprint(&public),
    });
    if as_json {
        println!("{info}");
    } else {
        println!(
            "✓ private key written to {} — keep it to yourself, and keep a copy somewhere safe",
            out.display()
        );
        println!(
            "  public key   {}",
            info["public_key"].as_str().unwrap_or("")
        );
        println!("  key id       {}", info["key_id"].as_str().unwrap_or(""));
        println!(
            "  fingerprint  {}",
            info["fingerprint"].as_str().unwrap_or("")
        );
        println!("Register the public key with the registry you publish to.");
    }
    Ok(())
}

/// A publisher handle, by the rule nodes check it with (an ember name's).
fn valid_handle(handle: &str) -> bool {
    hearthloom_daemon::plugins::valid_ember_name(handle)
}

/// Where a publisher key lives unless `--key`/`--out` says otherwise:
/// outside any package folder (`ember pack` refuses a key file anyway).
pub fn default_key_path() -> std::path::PathBuf {
    std::env::var_os("HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_default()
        .join(".config/hearthloom/publisher.key")
}

/// The release record for `package` signed with `key`: name, version,
/// protocol, scopes and publisher from the package's own manifest (the
/// publisher can be given instead), its sha256 and size, and the signature.
pub fn sign_release(bytes: &[u8], key: &SigningKey, publisher: Option<&str>) -> Result<Value> {
    let manifest = hearthloom_daemon::plugins::manifest_from_zip(bytes)?;
    let publisher = publisher
        .map(str::to_string)
        .or_else(|| manifest.publisher.clone())
        .filter(|p| !p.trim().is_empty())
        .ok_or_else(|| {
            anyhow!("no publisher: pass --publisher, or set \"publisher\" in hearthember.json")
        })?;
    if !valid_handle(&publisher) {
        bail!("{publisher:?} isn't a publisher handle (1-40 of a-z, 0-9 and -)");
    }
    let sha256: String = Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let mut scopes = manifest.scopes.clone();
    scopes.sort();
    let payload = release_payload(
        &manifest.name,
        &manifest.version,
        manifest.protocol,
        &scopes,
        &sha256,
        &publisher,
    );
    let sig = key.sign(payload.as_bytes());
    let public = key.verifying_key();
    // never hand out a signature this key doesn't verify
    public
        .verify_strict(payload.as_bytes(), &sig)
        .map_err(|_| anyhow!("the signature didn't verify — refusing"))?;
    Ok(json!({
        "name": manifest.name,
        "version": manifest.version,
        "protocol": manifest.protocol,
        "scopes": scopes,
        "publisher": publisher,
        "artifactSha256": sha256,
        "artifactSize": bytes.len(),
        "signature": {
            "alg": "ed25519",
            "keyId": key_id(&public),
            "sig": B64.encode(sig.to_bytes()),
        },
        "publicKey": B64.encode(public.as_bytes()),
        "fingerprint": fingerprint(&public),
    }))
}

/// `hearthloom ember sign`.
pub fn sign(package: &Path, key: &Path, publisher: Option<&str>, as_json: bool) -> Result<()> {
    let bytes =
        std::fs::read(package).with_context(|| format!("couldn't read {}", package.display()))?;
    let release = sign_release(&bytes, &load_key(key)?, publisher)?;
    if as_json {
        println!("{}", serde_json::to_string_pretty(&release)?);
        return Ok(());
    }
    let s = |k: &str| release[k].as_str().unwrap_or("").to_string();
    println!(
        "✓ signed {} {} as {}",
        s("name"),
        s("version"),
        s("publisher")
    );
    println!(
        "  scopes     {}",
        release["scopes"]
            .as_array()
            .map(|a| a
                .iter()
                .filter_map(|v| v.as_str())
                .collect::<Vec<_>>()
                .join(", "))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "none".into())
    );
    println!("  sha256     {}", s("artifactSha256"));
    println!(
        "  key id     {}",
        release["signature"]["keyId"].as_str().unwrap_or("")
    );
    println!(
        "  signature  {}",
        release["signature"]["sig"].as_str().unwrap_or("")
    );
    println!("With --json, this is the release record a registry takes.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package(manifest: &str) -> Vec<u8> {
        use std::io::Write;
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut buf);
            let opts = zip::write::SimpleFileOptions::default();
            zip.start_file("hearthember.json", opts).unwrap();
            zip.write_all(manifest.as_bytes()).unwrap();
            zip.start_file("recipes/a.md", opts).unwrap();
            zip.write_all(b"---recipe\nneeds: read\n---\nhi").unwrap();
        }
        buf.into_inner()
    }

    const MANIFEST: &str = r#"{"protocol":1,"name":"steer-pack","version":"1.2.0",
        "publisher":"jon","scopes":["read","notify","read"],
        "contributes":{"recipes":[{"path":"recipes/a.md"}]}}"#;

    #[test]
    fn test_a_release_signature_is_what_a_node_verifies() {
        let key = SigningKey::from_bytes(&[7u8; 32]);
        let bytes = package(MANIFEST);
        let release = sign_release(&bytes, &key, None).unwrap();
        assert_eq!(release["name"], "steer-pack");
        // sorted, duplicates kept (the format the older signer and nodes use)
        assert_eq!(release["scopes"], json!(["notify", "read", "read"]));
        assert_eq!(release["publisher"], "jon");
        // the node's own check, on the node's own payload
        let payload = hearthloom_daemon::registry_client::release_payload(
            "steer-pack",
            "1.2.0",
            1,
            &["notify".into(), "read".into(), "read".into()],
            release["artifactSha256"].as_str().unwrap(),
            "jon",
        );
        hearthloom_daemon::registry_client::verify_ed25519(
            release["publicKey"].as_str().unwrap(),
            &payload,
            release["signature"]["sig"].as_str().unwrap(),
        )
        .unwrap();
        // and the node names the key by the same fingerprint
        assert_eq!(
            hearthloom_daemon::registry_client::key_fingerprint(
                release["publicKey"].as_str().unwrap()
            )
            .as_deref(),
            release["fingerprint"].as_str()
        );
        // another publisher signs another payload
        let other = sign_release(&bytes, &key, Some("someone")).unwrap();
        assert_ne!(other["signature"]["sig"], release["signature"]["sig"]);
        assert!(sign_release(&bytes, &key, Some("Not A Handle")).is_err());
        assert!(sign_release(&bytes, &key, Some("-leading")).is_err());
    }

    #[test]
    fn test_key_names_match_the_registry_formats() {
        let public = SigningKey::from_bytes(&[1u8; 32]).verifying_key();
        let id = key_id(&public);
        assert!(id.starts_with("ed25519:") && id.len() == 8 + 20, "{id}");
        let fp = fingerprint(&public);
        assert!(fp.starts_with("ed25519:") && fp.len() == 8 + 32, "{fp}");
        assert_eq!(
            hearthloom_daemon::registry_client::key_fingerprint(&B64.encode(public.as_bytes()))
                .as_deref(),
            Some(fp.as_str())
        );
    }

    #[test]
    fn test_keygen_never_replaces_a_key_and_hides_it_from_others() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("ember.key");
        keygen(&path, true).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let first = std::fs::read_to_string(&path).unwrap();
        assert!(keygen(&path, true).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), first);
        let key = load_key(&path).unwrap();
        assert_eq!(B64.encode(key.to_bytes()), first.trim());
    }

    #[test]
    fn test_a_package_without_a_publisher_or_manifest_is_refused() {
        let key = SigningKey::from_bytes(&[7u8; 32]);
        let no_publisher = package(r#"{"protocol":1,"name":"x","version":"1.0.0","scopes":[]}"#);
        assert!(sign_release(&no_publisher, &key, None).is_err());
        assert!(sign_release(&no_publisher, &key, Some("jon")).is_ok());
        assert!(sign_release(b"not a zip", &key, Some("jon")).is_err());
    }
}
