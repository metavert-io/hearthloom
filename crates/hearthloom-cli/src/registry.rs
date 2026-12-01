//! Ember registry client — the install-from-registry contract of
//! the hearth registry protocol's client contract (§5), implemented CLI-side:
//! resolve → fetch → sha256 → verify the developer's Ed25519 release
//! signature (and the registry counter-signature when present) → show
//! scopes → stage through the daemon's EXISTING upload+install
//! endpoints. The daemon's install path is unchanged — a registry
//! install is a verified sideload with a human scope grant.
//!
//! No default registry: `--registry <url>` (or HEARTHLOOM_EMBER_REGISTRY,
//! else the older HEARTHLOOM_REGISTRY_URL) points anywhere that serves
//! /.well-known/hearth-registry (feature-detect: a missing well-known
//! degrades to `<url>/registry/v1`); `public` names the public registry.

use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};

use crate::client::Client;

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

pub struct Registry {
    /// the root URL as given (forwarded to a remote node's stage endpoint)
    root: String,
    /// e.g. https://registry.example.com/registry/v1
    base: String,
    /// org counter-sign key (base64 ed25519), when the registry has one
    countersign_key: Option<String>,
    /// What the approval prompt says about the registry's key (not pinned,
    /// or pinned and not matching), when anything (`registry_trust`).
    key_note: Option<String>,
    /// The registry's snapshot, removals and v2 approval keys, checked
    /// (`registry_trust`; a root-pinned registry must publish the first two).
    snapshot: Option<hearthloom_daemon::registry_trust::Snapshot>,
    removals: Option<hearthloom_daemon::registry_trust::Revocations>,
    public_keys: Vec<String>,
    /// Why nothing installs from this registry, when that's so (a pinned
    /// registry whose snapshot or removals didn't check out).
    refused: Option<String>,
    /// The public registry (pinned by its root): its installs go through the
    /// node's own stage, which remembers the key list (a rotation), snapshot
    /// and removals versions it has seen — this CLI keeps no such memory, so
    /// its own verdict never decides them.
    root_pinned: bool,
    http: reqwest::Client,
}

impl Registry {
    pub async fn connect(url: Option<String>) -> Result<Self> {
        // `--registry` or HEARTHLOOM_EMBER_REGISTRY (clap reads the env),
        // else the older setting (hearthloom-core `registry.rs`); there is
        // no built-in default — self-hosting talks to no outside registry
        // unless its owner chooses one. `public` with no public address is
        // refused, never sent elsewhere.
        let root = match url.filter(|u| !u.trim().is_empty()) {
            Some(u) => hearthloom_core::registry::registry_root(&u)
                .ok_or_else(|| anyhow!("`public` names no registry in this build yet"))?,
            None => hearthloom_core::registry::ember_registry().ok_or_else(|| {
                anyhow!("no ember registry: pass --registry <url> (or `public`), or set HEARTHLOOM_EMBER_REGISTRY")
            })?,
        };
        let http = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(120))
            .build()?;
        // discovery document; absent = older/other registry, degrade
        let well_known = http
            .get(format!("{root}/.well-known/hearth-registry"))
            .send()
            .await;
        let mut well_known_doc: Option<Value> = None;
        let (base, countersign_key) = match well_known {
            Ok(res) if res.status().is_success() => {
                let doc: Value = res.json().await.unwrap_or_default();
                well_known_doc = Some(doc.clone());
                let base = doc
                    .get("base")
                    .and_then(|b| b.as_str())
                    .map(String::from)
                    .unwrap_or_else(|| format!("{root}/registry/v1"));
                let key = doc
                    .pointer("/counterSign/publicKey")
                    .and_then(|k| k.as_str())
                    .filter(|k| !k.is_empty())
                    .map(String::from);
                (base, key)
            }
            _ => (format!("{root}/registry/v1"), None),
        };
        // whose approvals count: the public registry's through its root
        // key, another's through HEARTHLOOM_REGISTRY_KEY (the node does
        // the same, and remembers what a verified key list taught it)
        let standing = {
            use hearthloom_daemon::registry_trust as trust;
            let requires_root = hearthloom_core::registry::is_public(&root);
            let roots = trust::trusted_roots(&root, &[]);
            let keys_url = well_known_doc
                .as_ref()
                .and_then(|doc| doc.get("keys"))
                .and_then(|v| v.as_str())
                .map(String::from);
            let keys_doc = match keys_url {
                Some(url)
                    if (requires_root || !roots.is_empty())
                        && hearthloom_daemon::registry_client::same_origin(&url, &root) =>
                {
                    match http.get(&url).send().await {
                        Ok(res) if res.status().is_success() => res.json::<Value>().await.ok(),
                        _ => None,
                    }
                }
                _ => None,
            };
            // a pin holds for every registry, as on the node
            let pin = trust::configured_pin();
            trust::settle(
                &root,
                countersign_key.as_deref(),
                keys_doc.as_ref(),
                requires_root,
                &roots,
                None,
                pin.as_deref(),
                chrono::Utc::now(),
            )
        };
        let countersign_key = standing
            .approval_key(countersign_key.as_deref())
            .map(String::from);
        // the registry's snapshot and removals, as the node checks them
        // (without the node's memory of versions seen)
        let (snapshot, removals, public_keys, refused) = {
            use hearthloom_daemon::registry_trust::{self as trust, KeyStanding};
            let doc = well_known_doc.clone().unwrap_or_default();
            // a signed file discovery names: Ok(None) when it names none (an
            // older registry), Err when it names one that can't be read
            let fetch = |field: &'static str| {
                let url = doc.get(field).and_then(|v| v.as_str()).map(String::from);
                let root = root.clone();
                let http = http.clone();
                async move {
                    let Some(url) = url else {
                        return Ok::<_, String>(None);
                    };
                    if !hearthloom_daemon::registry_client::same_origin(&url, &root) {
                        return Err(format!("it names its {field} file on another address"));
                    }
                    let res = http
                        .get(&url)
                        .send()
                        .await
                        .map_err(|_| format!("its {field} file couldn't be read"))?;
                    if !res.status().is_success() {
                        return Err(format!("its {field} file couldn't be read"));
                    }
                    let bytes = res.bytes().await.map_err(|e| e.to_string())?.to_vec();
                    let value: Value = serde_json::from_slice(&bytes)
                        .map_err(|_| format!("its {field} file isn't JSON"))?;
                    Ok(Some((bytes, value)))
                }
            };
            let now = chrono::Utc::now();
            match &standing {
                KeyStanding::PinnedRoot(keys) => {
                    let snapshot = match fetch("snapshot").await {
                        Ok(Some((_, d))) => {
                            trust::verify_snapshot(&d, &keys.snapshot, &root, None, now)
                                .map_err(|e| format!("{e:#}"))
                        }
                        Ok(None) => Err("it publishes no snapshot".to_string()),
                        Err(e) => Err(e),
                    };
                    let removals = match fetch("revocations").await {
                        Ok(Some((bytes, d))) => {
                            let vouched = match &snapshot {
                                Ok(s) => s
                                    .vouches("revocations.json", &bytes)
                                    .map_err(|e| format!("{e:#}")),
                                Err(_) => Ok(()),
                            };
                            vouched.and_then(|_| {
                                trust::verify_revocations(&d, &keys.approval, &root)
                                    .map_err(|e| format!("{e:#}"))
                            })
                        }
                        Ok(None) => Err("it publishes no removals list".to_string()),
                        Err(e) => Err(e),
                    };
                    let refused = snapshot.as_ref().err().or(removals.as_ref().err()).cloned();
                    (snapshot.ok(), removals.ok(), keys.approval.clone(), refused)
                }
                KeyStanding::PinnedKey => {
                    let keys: Vec<String> = countersign_key.iter().cloned().collect();
                    // under a pin, removals the registry names must verify
                    match fetch("revocations").await {
                        Ok(Some((_, d))) => match trust::verify_revocations(&d, &keys, &root) {
                            Ok(r) => (None, Some(r), keys, None),
                            Err(e) => (None, None, keys, Some(format!("{e:#}"))),
                        },
                        Ok(None) => (None, None, keys, None),
                        Err(e) => (None, None, keys, Some(e)),
                    }
                }
                KeyStanding::Unpinned => {
                    (None, None, countersign_key.iter().cloned().collect(), None)
                }
                // a pinned registry whose keys don't check out: nothing from it
                KeyStanding::Refused(why) => (None, None, Vec::new(), Some(why.clone())),
            }
        };
        if matches!(
            standing,
            hearthloom_daemon::registry_trust::KeyStanding::PinnedRoot(_)
        ) && !hearthloom_daemon::registry_client::same_origin(&base, &root)
        {
            bail!("the registry's read API isn't on its own address — refusing");
        }
        let root_pinned = hearthloom_core::registry::is_public(&root);
        Ok(Registry {
            root,
            base,
            countersign_key,
            key_note: standing.note(),
            snapshot,
            removals,
            public_keys,
            refused,
            // by the registry, not by this CLI's own check: it remembers no
            // rotation, so after one it can refuse what the node accepts
            root_pinned,
            http,
        })
    }

    async fn get(&self, path: &str) -> Result<Value> {
        let res = self
            .http
            .get(format!("{}{path}", self.base))
            .send()
            .await
            .with_context(|| format!("couldn't reach the registry at {}", self.base))?;
        let status = res.status();
        if status.as_u16() == 404 {
            bail!("not found");
        }
        if !status.is_success() {
            bail!("the registry answered {status}");
        }
        let bytes = res.bytes().await?;
        // read-API files the snapshot vouches for (the index isn't needed
        // for a decision, and a dynamic registry's answer depends on its query)
        if let Some(snapshot) = &self.snapshot {
            let file = path.trim_start_matches('/');
            if !file.starts_with("index") {
                snapshot.vouches(file, &bytes)?;
            }
        }
        serde_json::from_slice(&bytes).map_err(|_| anyhow!("the registry's answer isn't JSON"))
    }

    pub async fn search(&self, query: &str, cloud: bool) -> Result<()> {
        let mut path = format!("/index?q={}", urlencode(query));
        if cloud {
            path.push_str("&context=cloud");
        }
        let res = self.get(&path).await?;
        // a static registry returns the whole list: filter here too
        let embers: Vec<Value> = res
            .get("embers")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|e| hearthloom_daemon::registry_client::index_entry_matches(e, query, cloud))
            .collect();
        if embers.is_empty() {
            println!("nothing matched {query:?} at {}", self.base);
            return Ok(());
        }
        for e in embers {
            // what it brings besides a program, when the registry says
            let count = |k: &str| {
                e.pointer(&format!("/contributes/{k}"))
                    .and_then(|v| v.as_array())
                    .map_or(0, Vec::len)
            };
            let brings = match (count("recipes"), count("skills")) {
                (0, 0) => String::new(),
                (r, s) => format!(" · brings {r} recipe(s), {s} skill(s)"),
            };
            println!(
                "{:24} {:10} {}  — {}{brings}",
                e.get("name").and_then(|v| v.as_str()).unwrap_or("?"),
                e.get("latestVersion")
                    .and_then(|v| v.as_str())
                    .unwrap_or("-"),
                e.get("publisher").and_then(|v| v.as_str()).unwrap_or("?"),
                e.get("description").and_then(|v| v.as_str()).unwrap_or(""),
            );
        }
        Ok(())
    }

    pub async fn info(&self, name: &str) -> Result<()> {
        let res = self
            .get(&format!("/embers/{name}"))
            .await
            .map_err(|e| anyhow!("{name}: {e}"))?;
        let ember = res.get("ember").cloned().unwrap_or_default();
        println!(
            "{} — {}",
            ember
                .get("displayName")
                .or(ember.get("name"))
                .and_then(|v| v.as_str())
                .unwrap_or(name),
            ember
                .get("description")
                .and_then(|v| v.as_str())
                .unwrap_or(""),
        );
        println!(
            "  publisher: {} · latest: {} · cloud-eligible: {}",
            ember
                .get("publisher")
                .and_then(|v| v.as_str())
                .unwrap_or("?"),
            ember
                .get("latestVersion")
                .and_then(|v| v.as_str())
                .unwrap_or("-"),
            ember
                .get("cloudEligible")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
        );
        for link in ["homepage", "sourceUrl"] {
            if let Some(url) = ember.get(link).and_then(|v| v.as_str()) {
                println!("  {link}: {url}");
            }
        }
        for v in res
            .get("versions")
            .and_then(|v| v.as_array())
            .unwrap_or(&vec![])
        {
            println!(
                "  {}  scopes [{}]{}  {}",
                v.get("version").and_then(|x| x.as_str()).unwrap_or("?"),
                v.get("scopes")
                    .and_then(|x| x.as_array())
                    .map(|a| a
                        .iter()
                        .filter_map(|s| s.as_str())
                        .collect::<Vec<_>>()
                        .join(", "))
                    .unwrap_or_default(),
                if v.get("countersigned")
                    .and_then(|x| x.as_bool())
                    .unwrap_or(false)
                {
                    "  ✓ registry-approved"
                } else {
                    ""
                },
                v.get("publishedAt")
                    .and_then(|x| x.as_str())
                    .map(|s| &s[..10.min(s.len())])
                    .unwrap_or(""),
            );
        }
        Ok(())
    }

    /// §5, steps 1–6. `client` is the target node (respects --url).
    #[allow(clippy::too_many_arguments)]
    pub async fn install(
        &self,
        client: &Client,
        name: &str,
        version: Option<String>,
        opts: &Approve,
        upgrade_host: bool,
    ) -> Result<i32> {
        if client.is_remote() || self.root_pinned {
            // remote node: IT stages and verifies (its cloud policy is
            // enforced server-side); we show scopes and approve.
            let staged = self.remote_stage(client, name, version).await?;
            Self::ensure_host(
                client,
                staged.get("requires_host").and_then(|v| v.as_str()),
                upgrade_host,
            )
            .await?;
            let answer = Self::approve_remote(&staged, client, opts, None)?;
            return Self::settle(client, &staged, answer).await;
        }
        let ember = self
            .get(&format!("/embers/{name}"))
            .await
            .map_err(|e| anyhow!("{name}: {e} (try `hearthloom ember search`)"))?;
        let version = match version {
            Some(v) => v,
            None => ember
                .pointer("/ember/latestVersion")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow!("{name} has no released versions"))?
                .to_string(),
        };
        let v = self.fetch_and_verify(name, &version).await?;
        Self::ensure_host(client, v.requires_host.as_deref(), upgrade_host).await?;
        let staged = Self::upload(client, &v, name, &version).await?;
        let answer = Self::approve(
            &staged,
            &v.scopes,
            &v.publisher,
            &v.trust_line(self.key_note.as_deref()),
            "",
            opts,
            None,
        )?;
        Self::settle(client, &staged, answer).await
    }

    /// Act on an answer: install what was granted, and say what a script
    /// can act on as the exit code an install from a path uses — 0 done, 3
    /// done with scopes withheld, 4 nothing installed for want of an
    /// approval (the text says what to add); a no at the prompt is an error.
    async fn settle(client: &Client, staged: &Value, answer: Answer) -> Result<i32> {
        match answer {
            Answer::Grant { scopes, withheld } => {
                Self::finish(client, staged, &scopes).await?;
                Ok(if withheld.is_empty() {
                    0
                } else {
                    crate::embers::EXIT_WITHHELD
                })
            }
            Answer::Declined => bail!("not installed"),
            Answer::NeedsApproval(why) => {
                eprintln!("{why}");
                Ok(crate::embers::EXIT_NEEDS_APPROVAL)
            }
        }
    }

    /// Check installed embers against the registry; update outdated
    /// ones through the full verification chain. Two guards:
    /// - a version the registry has never seen = a LOCAL build — never
    ///   force-matched to a same-named registry ember (skipped, loudly)
    /// - an update that wants scopes beyond what's currently granted
    ///   always prompts with the delta, even under --yes
    pub async fn update(
        &self,
        client: &Client,
        only: Option<String>,
        check: bool,
        opts: &Approve,
    ) -> Result<i32> {
        let installed = client.get("/v1/plugins", &[]).await?;
        let mut rows: Vec<Value> = installed
            .get("plugins")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        if let Some(only) = &only {
            rows.retain(|r| r.get("name").and_then(|v| v.as_str()) == Some(only.as_str()));
            if rows.is_empty() {
                bail!("{only} isn't installed on {}", client.base_url());
            }
        }
        if rows.is_empty() {
            println!("no embers installed.");
            return Ok(0);
        }
        let mut outdated: Vec<(String, String, String, Vec<String>)> = Vec::new();
        for row in &rows {
            let name = row
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            let have = row
                .get("version")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            let granted: Vec<String> = row
                .get("granted_scopes")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|s| s.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default();
            if row.get("pinned").and_then(|p| p.as_bool()) == Some(true) {
                println!(
                    "· {name} {have} — pinned, left as it is (`hearthloom ember unpin {name}`)"
                );
                continue;
            }
            let page = match self.get(&format!("/embers/{name}")).await {
                Ok(p) => p,
                Err(_) => {
                    println!("· {name} {have} — not in this registry, skipped");
                    continue;
                }
            };
            // GUARD: the installed version must be one the registry
            // published, or this is a local build wearing a registry name.
            let known = page
                .get("versions")
                .and_then(|v| v.as_array())
                .map(|list| {
                    list.iter()
                        .any(|v| v.get("version").and_then(|x| x.as_str()) == Some(have.as_str()))
                })
                .unwrap_or(false);
            if !known {
                println!(
                    "· {name} {have} — local build (this version was never published here), skipped"
                );
                continue;
            }
            let latest = page
                .pointer("/ember/latestVersion")
                .and_then(|v| v.as_str())
                .unwrap_or(&have)
                .to_string();
            if semver_gt(&latest, &have) {
                println!("· {name} {have} → {latest}");
                outdated.push((name, have, latest, granted));
            } else {
                println!("· {name} {have} — up to date");
            }
        }
        if outdated.is_empty() {
            println!("nothing to update.");
            return Ok(0);
        }
        if check {
            println!(
                "{} update{} available (run without --check to apply)",
                outdated.len(),
                if outdated.len() == 1 { "" } else { "s" }
            );
            return Ok(0);
        }
        // One ember that can't be updated never stops the rest: each is
        // settled on its own, and the exit code is the worst of them,
        // whatever order they came in — needs approval (4) over refused on
        // a hosted node (5) over an error (1) over scopes withheld (3) over
        // done (0) — as a script reads an install's.
        let mut worst = 0;
        let mut fold = |code: i32| {
            if update_rank(code) > update_rank(worst) {
                worst = code;
            }
        };
        for (name, _have, latest, held) in outdated {
            let settled = async {
                if client.is_remote() || self.root_pinned {
                    let staged = self.remote_stage(client, &name, Some(latest)).await?;
                    let answer = Self::approve_remote(&staged, client, opts, Some(&held))?;
                    Self::settle_update(client, &staged, &name, answer).await
                } else {
                    let v = self.fetch_and_verify(&name, &latest).await?;
                    let staged = Self::upload(client, &v, &name, &latest).await?;
                    let answer = Self::approve(
                        &staged,
                        &v.scopes,
                        &v.publisher,
                        &v.trust_line(self.key_note.as_deref()),
                        "",
                        opts,
                        Some(&held),
                    )?;
                    Self::settle_update(client, &staged, &name, answer).await
                }
            }
            .await;
            match settled {
                Ok(code) => fold(code),
                Err(e) => {
                    eprintln!("  {name} wasn't updated: {e:#}");
                    fold(1);
                }
            }
        }
        Ok(worst)
    }

    /// An update's answer: a no at the prompt skips that ember.
    async fn settle_update(
        client: &Client,
        staged: &Value,
        name: &str,
        answer: Answer,
    ) -> Result<i32> {
        match answer {
            Answer::Declined => {
                println!("  skipped {name}");
                Ok(0)
            }
            answer => Self::settle(client, staged, answer).await,
        }
    }

    /// §5 steps 2–4: download, hash-check, developer-signature-check,
    /// counter-signature-check. Everything install and update share.
    async fn fetch_and_verify(&self, name: &str, version: &str) -> Result<Verified> {
        if let Some(why) = &self.refused {
            bail!("nothing installs from this registry: {why} — refusing");
        }
        let record = self.get(&format!("/embers/{name}/{version}")).await?;
        let download = record
            .get("download")
            .and_then(|v| v.as_str())
            .ok_or_else(|| anyhow!("the version record carries no download URL"))?;
        eprintln!("fetching {name} {version}…");
        let bytes = self
            .http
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
        let sig = record.get("signature").cloned().unwrap_or_default();
        let key_id = sig.get("keyId").and_then(|v| v.as_str()).unwrap_or("");
        // a handle goes into a registry URL: a plain one only
        if !hearthloom_daemon::plugins::valid_ember_name(&publisher) {
            bail!(
                "the version record names {publisher:?}, which isn't a publisher handle — refusing"
            );
        }
        let pub_doc = self.get(&format!("/publishers/{publisher}")).await?;
        let pubkey = hearthloom_daemon::registry_client::publisher_key(
            &pub_doc,
            &publisher,
            key_id,
            record.get("publishedAt").and_then(|v| v.as_str()),
        )?;
        let pubkey = pubkey.as_str();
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
        let payload = format!(
            "hearth-ember-release.v1\nname={name}\nversion={version}\nprotocol={}\nscopes={}\nsha256={digest}\npublisher={publisher}\n",
            record.get("protocol").and_then(|v| v.as_i64()).unwrap_or(1),
            scopes.join(","),
        );
        verify_ed25519(
            pubkey,
            &payload,
            sig.get("sig").and_then(|v| v.as_str()).unwrap_or(""),
        )
        .context("developer signature verification FAILED — refusing")?;
        let reviewed = match (
            record.get("countersign").filter(|c| !c.is_null()),
            &self.countersign_key,
        ) {
            (Some(cs), Some(org_key)) => {
                // signed at second precision; may be served with millis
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
                    let payload = format!(
                        "hearth-ember-approval.v1\nsha256={digest}\napprovedAt={ts}\noperator={operator}\n"
                    );
                    verify_ed25519(org_key, &payload, sig).is_ok()
                });
                if !ok {
                    bail!("registry counter-signature verification FAILED — refusing");
                }
                true
            }
            _ => false,
        };
        // what the registry withdrew, and keys it revoked, install nowhere
        let signer =
            hearthloom_daemon::registry_client::key_fingerprint(pubkey).unwrap_or_default();
        if let Some(removals) = &self.removals {
            if let Some(e) = removals.covering(name, version, Some(&digest)) {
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
        let approvals = hearthloom_daemon::registry_trust::check_approvals(
            &record,
            &digest,
            &signer,
            &self.public_keys,
            &[],
        );
        let reviewed = reviewed || approvals.public.is_some();
        let human_review = approvals.public == Some(true);
        let requires_host = record
            .get("manifest")
            .and_then(|m| m.get("requires"))
            .and_then(|r| r.get("host"))
            .and_then(|h| h.as_str())
            .map(String::from);
        Ok(Verified {
            human_review,
            bytes: bytes.to_vec(),
            scopes,
            publisher,
            public_key: pubkey.to_string(),
            sig: sig
                .get("sig")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            protocol: record.get("protocol").and_then(|v| v.as_i64()).unwrap_or(1),
            reviewed,
            requires_host,
        })
    }

    /// Stage verified bytes on the node, and check the package asks for
    /// what its signed release names (the node checks the same for what it
    /// fetches itself, `registry_client::matches_signed_release`).
    async fn upload(client: &Client, v: &Verified, name: &str, version: &str) -> Result<Value> {
        // the release signature this CLI checked goes with the bytes: the
        // node checks it again itself, and only then records who signed it
        // (the key's fingerprint) — it takes no one's word for that
        let staged = client
            .post_bytes_query(
                "/v1/plugins/upload",
                &[
                    ("publisher", v.publisher.clone()),
                    ("public_key", v.public_key.clone()),
                    ("sig", v.sig.clone()),
                    ("protocol", v.protocol.to_string()),
                ],
                v.bytes.clone(),
            )
            .await?;
        // the name its release was signed under, or the package would be
        // installed over whatever ember carries the name it gives itself
        let staged_name = staged.get("name").and_then(|x| x.as_str()).unwrap_or("");
        if staged_name != name {
            bail!(
                "the package says it's {staged_name:?}, but its signed release is {name:?} — refusing"
            );
        }
        let mut asks = crate::embers::strings(staged.get("requested_scopes"));
        let mut signed = v.scopes.clone();
        asks.sort();
        asks.dedup();
        signed.sort();
        signed.dedup();
        let staged_version = staged.get("version").and_then(|x| x.as_str()).unwrap_or("");
        if asks != signed || staged_version != version {
            bail!(
                "the package asks for {} at version {staged_version}, but its signed release names {} at {version} — refusing",
                asks.join(", "),
                signed.join(", ")
            );
        }
        Ok(staged)
    }

    /// Install what was staged and approved, with exactly `granted`.
    async fn finish(client: &Client, staged: &Value, granted: &[String]) -> Result<()> {
        let path = staged
            .get("path")
            .and_then(|x| x.as_str())
            .ok_or_else(|| anyhow!("staging failed: {staged}"))?;
        let res = client
            .post(
                "/v1/plugins/install",
                &json!({"path": path, "scopes": granted}),
            )
            .await?;
        let field = |k: &str, from: &Value| {
            from.get(k)
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string()
        };
        println!(
            "✓ installed {} v{} — {}",
            field("installed", &res),
            field("version", &res),
            crate::embers::after_install(staged),
        );
        Ok(())
    }

    /// The approval for a package a remote node staged and verified itself.
    fn approve_remote(
        staged: &Value,
        client: &Client,
        opts: &Approve,
        held: Option<&[String]>,
    ) -> Result<Answer> {
        let scopes = crate::embers::strings(staged.get("scopes"));
        let publisher = staged
            .get("publisher")
            .and_then(|v| v.as_str())
            .unwrap_or("?");
        let mut trust = if staged.get("review").and_then(|v| v.as_str()) == Some("human") {
            "✓ verified by the node · ✓ registry-reviewed (a person reviewed this version)"
                .to_string()
        } else if staged
            .get("reviewed")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
        {
            "✓ verified by the node · ✓ registry-approved".to_string()
        } else {
            "✓ verified by the node · NOT registry-approved".to_string()
        };
        if let Some(note) = staged.get("registry_note").and_then(|v| v.as_str()) {
            trust.push_str(&format!("\n  ⚠ {note}"));
        }
        Self::approve(
            staged,
            &scopes,
            publisher,
            &trust,
            &format!(" → {}", client.base_url()),
            opts,
            held,
        )
    }

    /// THE ONE APPROVAL every registry install and update goes through
    /// (0.5.102), on what the node staged: the signed release's scopes,
    /// what is installed now and the node's comparison of the two
    /// (`plugins::changes`). A person at a terminal sees all of it and
    /// answers. A script (`--yes`) gets, on a first install, only the
    /// scopes `--grant` names — never everything asked for, as an install
    /// from a path — and on an upgrade what it held plus what `--grant`
    /// names; and never an upgrade the comparison says needs review (a
    /// program where none ran, new public files) unless
    /// `--accept-changes`. `None` = declined at the prompt.
    fn approve(
        staged: &Value,
        signed: &[String],
        publisher: &str,
        trust: &str,
        target: &str,
        opts: &Approve,
        held_here: Option<&[String]>,
    ) -> Result<Answer> {
        let field = |k: &str| {
            staged
                .get(k)
                .and_then(|v| v.as_str())
                .unwrap_or("?")
                .to_string()
        };
        let (name, version) = (field("name"), field("version"));
        // what it holds now: the staging response's word, or — a node older
        // than 0.5.102 sends none — what the installed list said
        let held: Option<Vec<String>> = staged
            .get("installed")
            .filter(|v| !v.is_null())
            .map(|i| crate::embers::strings(i.get("granted_scopes")))
            .or_else(|| held_here.map(<[String]>::to_vec));
        println!("{name} {version} by {publisher}{target}");
        println!(
            "  scopes it asks for: {}",
            if signed.is_empty() {
                "(none)".to_string()
            } else {
                signed.join(", ")
            }
        );
        println!("  {trust}");
        // what it brings besides a program, in full — on a first install too
        for line in crate::embers::describe_contributions(staged) {
            println!("{line}");
        }
        for line in crate::embers::describe_changes(staged) {
            println!("{line}");
        }
        let grants = crate::embers::decide_grants(signed, held.as_deref(), &opts.grant);
        let verb = if held.is_some() {
            "updated"
        } else {
            "installed"
        };
        // nothing granted refuses a script (or a --grant naming none of it);
        // a person at the terminal with no --grant is asked about all of it
        // below
        let asks_a_person = !opts.yes && opts.grant.is_empty();
        if grants.granted.is_empty() && !signed.is_empty() && !asks_a_person {
            return Ok(Answer::NeedsApproval(format!(
                "{name} wasn't {verb}: nothing it asks for ({}) was granted. Name what it may do with --grant {}",
                signed.join(", "),
                signed.join(",")
            )));
        }
        if opts.yes {
            let review = crate::embers::needs_review(staged);
            if !review.is_empty() && !opts.accept_changes {
                return Ok(Answer::NeedsApproval(format!(
                    "{name} wasn't {verb}: {}. A script takes that only when it says so: re-run with --accept-changes",
                    review.join("; ")
                )));
            }
            if !grants.withheld.is_empty() {
                println!(
                    "  ⚠ not granted, so it may not work properly: {} (re-run with --grant {} to allow)",
                    grants.withheld.join(", "),
                    grants.withheld.join(",")
                );
            }
            return Ok(Answer::Grant {
                scopes: grants.granted,
                withheld: grants.withheld,
            });
        }
        // a person at the terminal: what it would get, said as it is
        let (scopes, withheld) = if opts.grant.is_empty() {
            (signed.to_vec(), Vec::new())
        } else {
            (grants.granted.clone(), grants.withheld.clone())
        };
        let new: Vec<String> = held
            .as_ref()
            .map(|h| scopes.iter().filter(|s| !h.contains(s)).cloned().collect())
            .unwrap_or_default();
        if !withheld.is_empty() {
            println!(
                "  won't get (not named in --grant): {}",
                withheld.join(", ")
            );
        }
        let ask = if held.is_some() { "update" } else { "install" };
        let prompt = if new.is_empty() {
            format!("{ask} {name}? [y/N] ")
        } else {
            println!(
                "  ⚠ it would get scopes it doesn't hold now: {}",
                new.join(", ")
            );
            format!("grant them and {ask} {name}? [y/N] ")
        };
        if !confirm(&prompt)? {
            return Ok(Answer::Declined);
        }
        Ok(Answer::Grant { scopes, withheld })
    }

    /// If the ember needs a newer hearthloom than the target runs,
    /// either upgrade the host first (--upgrade-host) or refuse with
    /// guidance. `req` is the ember's `requires.host` range.
    pub async fn ensure_host(client: &Client, req: Option<&str>, upgrade_host: bool) -> Result<()> {
        let Some(req) = req.filter(|r| !r.trim().is_empty()) else {
            return Ok(());
        };
        let info = client.get("/v1/version", &[]).await.unwrap_or_default();
        let current = info
            .get("current")
            .and_then(|v| v.as_str())
            .unwrap_or("0.0.0")
            .to_string();
        if version_satisfies(&current, req) {
            return Ok(());
        }
        if !upgrade_host {
            bail!(
                "this ember needs hearthloom {req} but the node is {current} — \n                   re-run with --upgrade-host, or `hearthloom upgrade` first"
            );
        }
        eprintln!("this ember needs hearthloom {req}; upgrading the host from {current}…");
        crate::ops::upgrade(client, false).await?;
        // wait for the daemon to come back on the new version
        for _ in 0..60 {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            if let Ok(h) = client.get("/health", &[]).await {
                let now = h.get("version").and_then(|v| v.as_str()).unwrap_or("");
                if version_satisfies(now, req) {
                    eprintln!("host upgraded to {now}; continuing the install…");
                    return Ok(());
                }
            }
        }
        bail!("timed out waiting for the host to finish upgrading");
    }

    /// Ask a remote node to stage+verify from ITS side (cloud policy
    /// enforced there); returns the staged descriptor.
    async fn remote_stage(
        &self,
        client: &Client,
        name: &str,
        version: Option<String>,
    ) -> Result<Value> {
        client
            .post(
                "/v1/plugins/registry/stage",
                &json!({"name": name, "version": version, "registry": self.root}),
            )
            .await
    }
}

/// How the approval of a registry install or update came out.
#[derive(Debug, PartialEq)]
pub enum Answer {
    /// Install with `scopes`; `withheld` were asked for and not granted.
    Grant {
        scopes: Vec<String>,
        withheld: Vec<String>,
    },
    /// No at the prompt.
    Declined,
    /// Nothing installed: a script's answer is missing something (the text
    /// says what) — exit 4, as an install from a path.
    NeedsApproval(String),
}

/// How a registry install or update is answered: `--yes` (a script),
/// `--grant` (the scopes it may have) and `--accept-changes` (an upgrade
/// that reaches further than scopes).
#[derive(Debug, Default, Clone)]
pub struct Approve {
    pub yes: bool,
    pub grant: Vec<String>,
    pub accept_changes: bool,
}

struct Verified {
    bytes: Vec<u8>,
    scopes: Vec<String>,
    publisher: String,
    /// The public key (base64) the release's signature was checked with,
    /// the signature, and the release's protocol: sent with the upload so
    /// the node can check it again.
    public_key: String,
    sig: String,
    protocol: i64,
    reviewed: bool,
    /// A person at the registry reviewed this version (a v2 approval).
    human_review: bool,
    requires_host: Option<String>,
}

impl Verified {
    fn trust_line(&self, key_note: Option<&str>) -> String {
        let line = if self.human_review {
            "✓ signature verified · ✓ registry-reviewed (a person reviewed this version)"
        } else if self.reviewed {
            "✓ signature verified · ✓ registry-approved (counter-signed)"
        } else {
            "✓ signature verified · NOT registry-approved — you trust this publisher"
        };
        match key_note {
            Some(note) => format!("{line}\n  ⚠ {note}"),
            None => line.to_string(),
        }
    }
}

fn confirm(prompt: &str) -> Result<bool> {
    use std::io::Write;
    eprint!("{prompt}");
    std::io::stderr().flush().ok();
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    Ok(matches!(line.trim(), "y" | "Y" | "yes"))
}

/// Segment-wise numeric version compare: is `a` newer than `b`?
/// (String compare would call 0.9.0 newer than 0.10.0.)
fn semver_gt(a: &str, b: &str) -> bool {
    let parse = |v: &str| -> Vec<u64> {
        v.trim_start_matches('v')
            .split(['.', '-', '+'])
            .map(|seg| seg.parse::<u64>().unwrap_or(0))
            .collect()
    };
    let (a, b) = (parse(a), parse(b));
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (
            a.get(i).copied().unwrap_or(0),
            b.get(i).copied().unwrap_or(0),
        );
        if x != y {
            return x > y;
        }
    }
    false
}

pub async fn uninstall(client: &Client, name: &str, yes: bool, as_json: bool) -> Result<()> {
    if !yes {
        use std::io::IsTerminal;
        if !std::io::stdin().is_terminal() {
            bail!("uninstalling needs --yes when no one is at a terminal to confirm");
        }
        use std::io::Write;
        eprint!("put out {name}? Its key is revoked and its program stops; its data folder stays. [y/N] ");
        std::io::stderr().flush().ok();
        let mut line = String::new();
        std::io::stdin().read_line(&mut line)?;
        if !matches!(line.trim(), "y" | "Y" | "yes") {
            bail!("not uninstalled");
        }
    }
    let res = client.delete(&format!("/v1/plugins/{name}"), &[]).await?;
    if as_json {
        println!(
            "{}",
            json!({"status": "uninstalled", "name": name, "data_dir_kept": res.get("data_dir_kept")})
        );
        return Ok(());
    }
    println!(
        "✓ uninstalled — data kept at {}",
        res.get("data_dir_kept")
            .and_then(|v| v.as_str())
            .unwrap_or("?"),
    );
    Ok(())
}

/// Client-side version-range check (mirror of the daemon's).
fn version_satisfies(current: &str, req: &str) -> bool {
    let parse = |s: &str| -> (u64, u64, u64) {
        let mut it = s
            .trim()
            .trim_start_matches('v')
            .split(['.', '-', '+'])
            .map(|x| x.parse::<u64>().unwrap_or(0));
        (
            it.next().unwrap_or(0),
            it.next().unwrap_or(0),
            it.next().unwrap_or(0),
        )
    };
    let req = req.trim();
    let (op, ver) = if let Some(r) = req.strip_prefix(">=") {
        (">=", r)
    } else if let Some(r) = req.strip_prefix("<=") {
        ("<=", r)
    } else if let Some(r) = req.strip_prefix('>') {
        (">", r)
    } else if let Some(r) = req.strip_prefix('<') {
        ("<", r)
    } else if let Some(r) = req.strip_prefix('=') {
        ("=", r)
    } else {
        (">=", req)
    };
    let (c, v) = (parse(current), parse(ver));
    match op {
        ">=" => c >= v,
        ">" => c > v,
        "<=" => c <= v,
        "<" => c < v,
        _ => c == v,
    }
}

fn verify_ed25519(pubkey_b64: &str, payload: &str, sig_b64: &str) -> Result<()> {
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

/// How bad one ember's update outcome is, for the worst of several.
fn update_rank(code: i32) -> u8 {
    match code {
        0 => 0,
        crate::embers::EXIT_WITHHELD => 1,
        crate::embers::EXIT_REFUSED_HOSTED => 3,
        crate::embers::EXIT_NEEDS_APPROVAL => 4,
        _ => 2,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_semver_gt() {
        assert!(semver_gt("0.10.0", "0.9.0"));
        assert!(semver_gt("1.0.0", "0.99.99"));
        assert!(semver_gt("v0.2.0", "0.1.9"));
        assert!(!semver_gt("0.1.0", "0.1.0"));
        assert!(!semver_gt("0.9.0", "0.10.0"));
        assert!(semver_gt("0.1.1", "0.1"));
    }

    /// A script's answer (`--yes`) never grants what nobody named: a first
    /// install gets only what `--grant` names, an upgrade what it held plus
    /// that, and an upgrade the node says needs review only with
    /// `--accept-changes`.
    #[test]
    fn test_a_scripts_answer_grants_only_what_was_named() {
        let s = |list: &[&str]| list.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let staged = |installed: serde_json::Value, review: &[&str]| {
            json!({"name": "x", "version": "2", "installed": installed,
                   "changes": {"upgrade": !installed.is_null(), "needs_review": review}})
        };
        let yes = |grant: &[&str], accept: bool| Approve {
            yes: true,
            grant: s(grant),
            accept_changes: accept,
        };
        let asks = s(&["read", "ingest"]);
        let grant = |scopes: &[&str], withheld: &[&str]| Answer::Grant {
            scopes: s(scopes),
            withheld: s(withheld),
        };
        let approve = |staged: &serde_json::Value, how: &Approve, held: Option<&[String]>| {
            Registry::approve(staged, &asks, "p", "t", "", how, held).unwrap()
        };
        let first = staged(serde_json::Value::Null, &[]);
        assert!(matches!(
            approve(&first, &yes(&[], false), None),
            Answer::NeedsApproval(_)
        ));
        assert_eq!(
            approve(&first, &yes(&["ingest"], false), None),
            grant(&["ingest"], &["read"])
        );
        let upgrade = staged(json!({"granted_scopes": ["ingest"]}), &[]);
        assert_eq!(
            approve(&upgrade, &yes(&[], false), None),
            grant(&["ingest"], &["read"]),
            "a wider scope is withheld"
        );
        assert_eq!(
            approve(&upgrade, &yes(&["read"], false), None),
            grant(&["read", "ingest"], &[])
        );
        let reach = staged(
            json!({"granted_scopes": ["read", "ingest"]}),
            &["it now runs a program on this machine"],
        );
        assert!(matches!(
            approve(&reach, &yes(&[], false), None),
            Answer::NeedsApproval(_)
        ));
        assert!(matches!(
            approve(&reach, &yes(&[], true), None),
            Answer::Grant { .. }
        ));
        // a node older than 0.5.102 says nothing of what's installed: what
        // the installed list said stands in, so an update isn't a first install
        let older = json!({"name": "x", "version": "2"});
        assert_eq!(
            approve(&older, &yes(&[], false), Some(&s(&["ingest"]))),
            grant(&["ingest"], &["read"])
        );
        // an upgrade that would keep none of what it asks for installs nothing
        let disjoint = staged(json!({"granted_scopes": ["notify"]}), &[]);
        assert!(matches!(
            approve(&disjoint, &yes(&[], false), None),
            Answer::NeedsApproval(_)
        ));
    }

    /// The worst of several updates is the same whatever order they came in.
    #[test]
    fn test_the_worst_update_outcome_wins_in_any_order() {
        let worst = |codes: &[i32]| {
            let mut w = 0;
            for &c in codes {
                if update_rank(c) > update_rank(w) {
                    w = c;
                }
            }
            w
        };
        assert_eq!(worst(&[3, 1]), 1);
        assert_eq!(worst(&[1, 3]), 1);
        assert_eq!(worst(&[0, 3, 4, 1]), 4);
        assert_eq!(worst(&[5, 1]), 5);
    }

    #[test]
    fn test_verify_roundtrip() {
        use base64::Engine;
        use ed25519_dalek::{Signer, SigningKey};
        let engine = base64::engine::general_purpose::STANDARD;
        let sk = SigningKey::from_bytes(&[7u8; 32]);
        let payload = "hearth-ember-release.v1\nname=x\nversion=1\nprotocol=1\nscopes=ingest\nsha256=ab\npublisher=p\n";
        let sig = engine.encode(sk.sign(payload.as_bytes()).to_bytes());
        let pk = engine.encode(sk.verifying_key().to_bytes());
        verify_ed25519(&pk, payload, &sig).unwrap();
        assert!(verify_ed25519(&pk, "tampered", &sig).is_err());
    }
}
