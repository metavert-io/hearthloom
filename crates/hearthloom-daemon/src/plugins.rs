//! Plugin lifecycle + the sidecar contract (docs/plugins.md, built
//! 2026-07-20). A plugin is a SEPARATE PROCESS talking to the loopback
//! API with a scoped PAT — never in-process code. This module owns:
//!
//! - the package format: a directory (or zip of one) with
//!   `hearthember.json` + optional `bin/<platform>` + optional `ui/`
//! - manifest validation (additive wire discipline: protocol integer,
//!   unknown fields ignored, capability strings)
//! - install/uninstall/enable (mint the PAT, copy the package under
//!   ~/.hearthloom/plugins/<name>/pkg, write/remove the launchd unit,
//!   registry row). Packages come from a folder or zip (labeled
//!   "unreviewed") or from a registry, whose releases registry_client.rs
//!   verifies (sha256, the publisher's Ed25519 signature, the registry's
//!   counter-signature) before they reach `install_from_dir`
//! - THE DEFAULT-DENY ROUTE TABLE for plugin-bound keys: an ordinary
//!   key passes the blanket auth on unscoped routes (the trusted-
//!   integration posture), but a key bound to a plugin reaches ONLY
//!   what its granted scopes map to below — otherwise the scope grant
//!   would be theater.
//!
//! Layout under ~/.hearthloom/plugins/<name>/:
//!   pkg/   — the installed package (manifest, bin, ui) — replaced on upgrade
//!   data/  — the plugin's file storage (daemon-written via /v1/plugins/self)
//!   key    — the sidecar's PAT secret, 0600 (the one place it exists)

use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::AppState;
use hearthloom_core::store::Actor;

/// Scopes a plugin may REQUEST. Deliberately small; grows with real
/// plugins, never speculatively. admin/peer/friend are infrastructure
/// scopes — never grantable to a plugin.
/// `mail.watch` (0.5.93): register mail watches and read what they
/// matched, as much of each message as the owner's view allows
/// (mail_embers.rs).
/// `mail.draft` (0.5.94): leave a reply draft for mail its watches
/// matched (mail_drafts.rs) — saved in Drafts, never sent.
/// `calendar.availability` (0.5.97): the owner's free windows, never what
/// an event is (/v1/plugins/self/calendar/free).
pub const PLUGIN_ALLOWED_SCOPES: &[&str] = &[
    "read",
    "ingest",
    "notify",
    "mail.watch",
    "mail.draft",
    "calendar.availability",
];

pub const PROTOCOL: i64 = 1;

#[derive(Debug, Clone, Deserialize)]
pub struct Manifest {
    pub protocol: i64,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub publisher: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub scopes: Vec<String>,
    /// Relative launch path per platform, e.g. {"darwin": "bin/sampler"}.
    /// Absent = no sidecar process (a pure-UI or externally-run plugin).
    #[serde(default)]
    pub launch: std::collections::HashMap<String, String>,
    /// "mirror" replicates KV + files to the peer; default "local-only".
    #[serde(default)]
    pub sync: Option<String>,
    /// Reads THIS machine (screen, apps, local software) — never offers
    /// itself on cloud nodes.
    #[serde(default, alias = "localOnly")]
    pub local_only: bool,
    /// Where the sidecar belongs: "local" (reads this machine — never a
    /// cloud node), "cloud" (belongs on the always-on node), "any"
    /// (default). localOnly=true is the legacy alias for "local".
    #[serde(default)]
    pub placement: Option<String>,
    /// "single" (default): a mirror-sync'd sidecar runs in ONE place
    /// across a pair (the runner lease). "per-node": duplicates are
    /// MEANINGFUL — run wherever installed (presence samplers: each
    /// machine's presence is its own fact).
    #[serde(default)]
    pub runner: Option<String>,
    /// Host dependency, e.g. {"host": ">=0.5.25"} — the minimum
    /// hearthloom this ember needs (npm `engines` pattern). Install is
    /// refused when the running host is older.
    #[serde(default)]
    pub requires: Option<Value>,
    /// Declarative settings: [{key, label, type: string|number|boolean|
    /// list, default?, help?}]. The dashboard renders the form on the
    /// ember's Integrations card and writes the values into the
    /// ember's own `config` KV — embers just read KV, no settings UI
    /// to build.
    #[serde(default)]
    pub config: Option<Value>,
    /// UI contributions — see ui_contributions().
    #[serde(default)]
    pub ui: Option<Value>,
    /// Public files: [{path, file, type?}] — a file from the ember's
    /// own data store served WITHOUT auth at a fixed address under
    /// /.well-known/ (a third-party app's domain-verification key, the
    /// Tesla Fleet API case). Shown on the grant screen; one ember per
    /// path. See serve_well_known().
    #[serde(default)]
    pub publish: Vec<PublishEntry>,
    /// What it brings besides a program (0.5.102): agent recipes and Agent
    /// Skills, as text in its package. They reach an agent only once the
    /// owner adopts each at its text (store `ember_contributions`).
    #[serde(default)]
    pub contributes: Contributes,
    // "signature" is reserved (additive) for a registry's countersignature.
}

/// `contributes`: package paths of agent recipes (a `---recipe` file each)
/// and Agent Skills (a folder with SKILL.md each).
#[derive(Debug, Clone, Default, Deserialize, serde::Serialize, PartialEq)]
pub struct Contributes {
    #[serde(default)]
    pub recipes: Vec<ContributionPath>,
    #[serde(default)]
    pub skills: Vec<ContributionPath>,
}

#[derive(Debug, Clone, Deserialize, serde::Serialize, PartialEq)]
pub struct ContributionPath {
    pub path: String,
}

/// The most a package may contribute, and the most one item may hold.
const MAX_CONTRIBUTIONS: usize = 50;
const CONTRIBUTION_BYTES: u64 = 64 * 1024;

#[derive(Debug, Clone, Deserialize, serde::Serialize)]
pub struct PublishEntry {
    /// The public address, e.g. "/.well-known/appspecific/x.pem".
    pub path: String,
    /// Relative path inside the ember's data store (/v1/plugins/self/files).
    pub file: String,
    /// Content-Type; default text/plain.
    #[serde(default, rename = "type")]
    pub content_type: Option<String>,
}

/// Public files are tiny by nature (keys, verification tokens).
pub const PUBLISH_MAX_BYTES: u64 = 64 * 1024;

/// A clean public address under /.well-known/: [A-Za-z0-9._-] segments,
/// no dot-segments, bounded length.
pub fn valid_publish_path(path: &str) -> bool {
    let Some(rest) = path.strip_prefix("/.well-known/") else {
        return false;
    };
    // The node's own OAuth documents (oauth.rs) and anything OpenID: an
    // ember answering there could point MCP clients at an authorization
    // server of its choosing. Compared ignoring case.
    let first = rest.split('/').next().unwrap_or("").to_ascii_lowercase();
    if first.starts_with("oauth-") || first.starts_with("openid-") {
        return false;
    }
    path.len() <= 200
        && !rest.is_empty()
        && rest.split('/').all(|seg| {
            !seg.is_empty()
                && seg != "."
                && seg != ".."
                && seg
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        })
}

/// An ember name: 1-40 chars of [a-z0-9-], not starting with '-'. The
/// manifest rule, and the check before a name goes into a registry URL.
pub fn valid_ember_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 40
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !name.starts_with('-')
}

impl Manifest {
    pub fn validate(&self) -> Result<()> {
        if self.protocol != PROTOCOL {
            bail!(
                "manifest protocol {} unsupported (this node speaks {PROTOCOL})",
                self.protocol
            );
        }
        if !valid_ember_name(&self.name) {
            bail!(
                "plugin name must be 1-40 chars of [a-z0-9-] (got {:?})",
                self.name
            );
        }
        // names the node's own /v1/plugins/<word> routes use
        if [
            "self",
            "ui",
            "contributions",
            "own-keys",
            "registry",
            "inspect",
            "upload",
            "install",
        ]
        .contains(&self.name.as_str())
        {
            bail!("{:?} is a reserved name", self.name);
        }
        if self.version.trim().is_empty() {
            bail!("manifest needs a version");
        }
        for scope in &self.scopes {
            if !PLUGIN_ALLOWED_SCOPES.contains(&scope.as_str()) {
                bail!(
                    "plugins may request only: {} (asked for {scope:?})",
                    PLUGIN_ALLOWED_SCOPES.join(", ")
                );
            }
        }
        if let Some(req) = self.host_requirement() {
            if req.trim().is_empty() {
                bail!("requires.host must be a version range like \">=0.5.25\"");
            }
        }
        if let Some(cfg) = &self.config {
            let items = cfg
                .as_array()
                .ok_or_else(|| anyhow!("config must be an array"))?;
            for item in items {
                let key = item.get("key").and_then(|k| k.as_str()).unwrap_or("");
                if key.is_empty()
                    || key.starts_with("__")
                    || !key
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
                {
                    bail!("config keys are [a-z0-9_] (got {key:?})");
                }
                let ty = item
                    .get("type")
                    .and_then(|t| t.as_str())
                    .unwrap_or("string");
                if !matches!(ty, "string" | "number" | "boolean" | "list") {
                    bail!("config type must be string|number|boolean|list");
                }
            }
        }
        if let Some(r) = &self.runner {
            if !matches!(r.as_str(), "single" | "per-node") {
                bail!("runner must be \"single\" or \"per-node\"");
            }
        }
        if let Some(p) = &self.placement {
            if !matches!(p.as_str(), "local" | "cloud" | "any") {
                bail!("placement must be \"local\", \"cloud\", or \"any\"");
            }
        }
        if let Some(sync) = &self.sync {
            if !matches!(sync.as_str(), "mirror" | "local-only") {
                bail!("sync must be \"mirror\" or \"local-only\"");
            }
        }
        let mut seen = std::collections::HashSet::new();
        for p in &self.publish {
            if !valid_publish_path(&p.path) {
                bail!(
                    "publish paths must be clean addresses under /.well-known/ (got {:?})",
                    p.path
                );
            }
            if safe_rel_path(&p.file).is_err() {
                bail!(
                    "publish file {:?} must be a clean path in the ember's data store",
                    p.file
                );
            }
            if !seen.insert(p.path.as_str()) {
                bail!("{:?} is published twice", p.path);
            }
        }
        let n = self.contributes.recipes.len() + self.contributes.skills.len();
        if n > MAX_CONTRIBUTIONS {
            bail!("an ember contributes at most {MAX_CONTRIBUTIONS} recipes and skills");
        }
        for c in self
            .contributes
            .recipes
            .iter()
            .chain(self.contributes.skills.iter())
        {
            // as written: a leading `/` would make it a path on the machine
            if safe_rel_path(&c.path).ok() != Some(c.path.as_str()) || c.path.contains('\\') {
                bail!(
                    "contributes names {:?}: a path inside the package, no leading /, no . or .. parts",
                    c.path
                );
            }
        }
        Ok(())
    }
}

impl Manifest {
    /// placement > localOnly alias > "any".
    pub fn effective_placement(&self) -> &str {
        match self.placement.as_deref() {
            Some(p) => p,
            None if self.local_only => "local",
            None => "any",
        }
    }

    /// May a sidecar launch on THIS node? (cloud nodes run no local
    /// sidecars in v1 regardless — that check stays at the call site)
    pub fn placement_allows_here(&self) -> bool {
        let cloud = crate::monitor::node_kind() == "cloud";
        match self.effective_placement() {
            "local" => !cloud,
            "cloud" => cloud,
            _ => true,
        }
    }

    /// The `requires.host` version range, if declared.
    pub fn host_requirement(&self) -> Option<String> {
        self.requires
            .as_ref()?
            .get("host")?
            .as_str()
            .map(|s| s.to_string())
    }
}

/// The rust target triple for this build's platform (for the host
/// self-update download key).
pub fn host_target() -> &'static str {
    match (std::env::consts::ARCH, std::env::consts::OS) {
        ("aarch64", "macos") => "aarch64-apple-darwin",
        ("x86_64", "macos") => "x86_64-apple-darwin",
        ("x86_64", "linux") => "x86_64-unknown-linux-gnu",
        ("aarch64", "linux") => "aarch64-unknown-linux-gnu",
        _ => "unknown",
    }
}

fn parse_ver(s: &str) -> (u64, u64, u64) {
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
}

/// Does `current` satisfy the requirement `req`? A leading operator
/// (>=, >, <=, <, =) is honored; bare means ">=".
pub fn version_satisfies(current: &str, req: &str) -> bool {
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
    let (c, v) = (parse_ver(current), parse_ver(ver));
    match op {
        ">=" => c >= v,
        ">" => c > v,
        "<=" => c <= v,
        "<" => c < v,
        _ => c == v,
    }
}

pub fn plugins_root(state: &AppState) -> PathBuf {
    state.home.root().join("plugins")
}

pub fn plugin_dir(state: &AppState, name: &str) -> PathBuf {
    plugins_root(state).join(name)
}

/// The manifest filename. Plugins are branded EMBERS (Jon 2026-07-20);
/// `hearthember.json` is the canonical name, `hearthplugin.json` the
/// accepted fallback from the day-one packages. Wire/disk identifiers
/// (routes, tables, ~/.hearthloom/plugins/) stay `plugins` — frozen
/// internals under the ember brand, the Memories/#browse precedent.
pub const MANIFEST_NAMES: &[&str] = &["hearthember.json", "hearthplugin.json"];

pub fn manifest_path(dir: &Path) -> Option<PathBuf> {
    MANIFEST_NAMES
        .iter()
        .map(|n| dir.join(n))
        .find(|p| p.exists())
}

/// Parse + validate a package directory's manifest.
/// Pages under `ui/` that listen for window messages themselves instead of
/// loading /assets/ember.js, the handshake every ember page shares (it
/// checks who is talking: the dashboard, never a sibling frame, an opener or
/// a site framing the page). `hearthloom ember validate` warns about each.
pub fn ui_handshake_warnings(dir: &Path) -> Vec<String> {
    const LISTENERS: [&str; 4] = [
        "addEventListener(\"message\"",
        "addEventListener('message'",
        "addEventListener(`message`",
        "onmessage=",
    ];
    let mut out = Vec::new();
    let mut stack = vec![dir.join("ui")];
    while let Some(folder) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            if !matches!(
                path.extension().and_then(|e| e.to_str()),
                Some("html" | "htm" | "js" | "mjs")
            ) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
            if LISTENERS.iter().any(|l| compact.contains(l)) {
                out.push(format!(
                    "{} listens for window messages itself: load /assets/ember.js instead \
                     (it checks who is talking), or accept a message only when \
                     ev.source === window.parent && ev.origin === location.origin",
                    path.strip_prefix(dir).unwrap_or(&path).display()
                ));
            }
        }
    }
    out.sort();
    out
}

pub fn load_manifest(dir: &Path) -> Result<Manifest> {
    let path =
        manifest_path(dir).ok_or_else(|| anyhow!("no hearthember.json in {}", dir.display()))?;
    let raw = std::fs::read_to_string(&path)?;
    let manifest: Manifest =
        serde_json::from_str(&raw).with_context(|| format!("{} didn't parse", path.display()))?;
    manifest.validate()?;
    Ok(manifest)
}

/// Recursive copy for the package install (small trees; sync, called
/// from spawn_blocking).
fn copy_tree(src: &Path, dst: &Path) -> Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        let to = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_tree(&entry.path(), &to)?;
        } else if ty.is_file() {
            std::fs::copy(entry.path(), &to)?;
        } // symlinks are skipped — a package carries plain files
    }
    Ok(())
}

fn launchd_label(name: &str) -> String {
    format!("com.hearthloom.plugin.{name}")
}

fn launchd_plist_path(name: &str) -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_default();
    PathBuf::from(home)
        .join("Library/LaunchAgents")
        .join(format!("{}.plist", launchd_label(name)))
}

/* ————— running an ember's sidecar: launchd on a Mac, the daemon's own
supervisor (sidecar.rs) everywhere else ————— */

/// The `launch` entry for THIS machine: the exact target triple first
/// (`x86_64-unknown-linux-gnu` — a package can carry one binary per
/// architecture), then the OS key (`darwin` / `linux`).
pub fn launch_entry(manifest: &Manifest) -> Option<&String> {
    let os_key = match std::env::consts::OS {
        "macos" => "darwin",
        other => other,
    };
    manifest
        .launch
        .get(host_target())
        .or_else(|| manifest.launch.get(os_key))
}

/// launchd owns sidecars on a Mac; the daemon supervises them
/// everywhere else. `HEARTHLOOM_SIDECAR_BACKEND=supervisor` forces the
/// supervisor on a Mac (testing the hosted path locally).
fn use_launchd() -> bool {
    cfg!(target_os = "macos")
        && std::env::var("HEARTHLOOM_SIDECAR_BACKEND")
            .map(|v| v != "supervisor")
            .unwrap_or(true)
}

fn sidecar_env(state: &AppState, name: &str) -> Vec<(String, String)> {
    let port = std::env::var("HEARTHLOOM_PORT").unwrap_or_else(|_| "43278".into());
    vec![
        ("HEARTHLOOM_URL".into(), format!("http://127.0.0.1:{port}")),
        (
            "HEARTHLOOM_PLUGIN_KEY_FILE".into(),
            plugin_dir(state, name).join("key").display().to_string(),
        ),
        ("HEARTHLOOM_PLUGIN_NAME".into(), name.to_string()),
    ]
}

/// Start an ember's sidecar on this machine (no-op when its package
/// has no binary for this platform).
pub fn sidecar_start(state: &AppState, manifest: &Manifest) -> Result<()> {
    let Some(rel) = launch_entry(manifest) else {
        return Ok(());
    };
    let name = &manifest.name;
    // The program must be one in the ember's own package. The manifest
    // comes from the database, and a restored database can say anything:
    // an absolute launch entry would replace the package folder in the
    // join below, and `..` would climb out of it (0.5.100).
    if !plain_relative(Path::new(name)) || name.contains('/') || !plain_relative(Path::new(rel)) {
        bail!("ember {name:?}: its launch entry {rel:?} isn't a program inside its package");
    }
    let bin = plugin_dir(state, name).join("pkg").join(rel);
    if !bin.exists() {
        bail!("manifest launch entry points at {rel:?}, which isn't in the package");
    }
    // The binary must be executable — zips don't always preserve mode.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755));
    }
    if use_launchd() {
        return launchd_install(state, name, &bin);
    }
    crate::sidecar::start(crate::sidecar::Spec {
        name: name.clone(),
        bin,
        env: sidecar_env(state, name),
        log: plugin_dir(state, name).join("plugin.log"),
        cwd: plugin_dir(state, name),
    })
}

/// One or more plain path segments: no root, no `.`, no `..`.
fn plain_relative(path: &Path) -> bool {
    let mut parts = path.components().peekable();
    parts.peek().is_some() && parts.all(|c| matches!(c, std::path::Component::Normal(_)))
}

pub fn sidecar_stop(name: &str) {
    if use_launchd() {
        launchd_remove(name);
    } else {
        crate::sidecar::stop(name);
    }
}

/// Is the sidecar running right now (launchd-loaded or supervised)?
pub fn sidecar_running(name: &str) -> bool {
    if use_launchd() {
        launchd_loaded(name)
    } else {
        crate::sidecar::running(name)
    }
}

/// Boot: supervised sidecars don't survive a daemon restart the way
/// launchd units do, so start every enabled one that belongs here (the
/// runner lease still decides for mirror-sync'd embers).
pub fn start_enabled_sidecars(state: &AppState) {
    if use_launchd() {
        return;
    }
    let Ok(rows) = state.store.list_plugins() else {
        return;
    };
    for row in rows.into_iter().filter(|r| r.enabled) {
        let Ok(manifest) = serde_json::from_value::<Manifest>(row.manifest) else {
            continue;
        };
        if manifest.placement_allows_here() && lease_allows_launch(state, &manifest) {
            if let Err(e) = sidecar_start(state, &manifest) {
                tracing::warn!("ember {}: couldn't start its sidecar: {e:#}", manifest.name);
            }
        }
    }
}

/// Write + load the launchd unit for a plugin's sidecar binary.
fn launchd_install(state: &AppState, name: &str, bin: &Path) -> Result<()> {
    let plist = launchd_plist_path(name);
    if let Some(parent) = plist.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let port = std::env::var("HEARTHLOOM_PORT").unwrap_or_else(|_| "43278".into());
    let log = plugin_dir(state, name).join("plugin.log");
    let key_file = plugin_dir(state, name).join("key");
    std::fs::write(
        &plist,
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key><string>{label}</string>
    <key>ProgramArguments</key>
    <array><string>{bin}</string></array>
    <key>EnvironmentVariables</key>
    <dict>
        <key>HEARTHLOOM_URL</key><string>http://127.0.0.1:{port}</string>
        <key>HEARTHLOOM_PLUGIN_KEY_FILE</key><string>{key_file}</string>
        <key>HEARTHLOOM_PLUGIN_NAME</key><string>{name}</string>
    </dict>
    <key>RunAtLoad</key><true/>
    <key>KeepAlive</key><true/>
    <key>StandardOutPath</key><string>{log}</string>
    <key>StandardErrorPath</key><string>{log}</string>
</dict>
</plist>
"#,
            label = launchd_label(name),
            bin = bin.display(),
            key_file = key_file.display(),
            log = log.display(),
        ),
    )?;
    let _ = std::process::Command::new("launchctl")
        .args(["unload", plist.to_str().unwrap_or_default()])
        .output();
    let out = std::process::Command::new("launchctl")
        .args(["load", plist.to_str().unwrap_or_default()])
        .output()
        .context("running launchctl load")?;
    if !out.status.success() {
        bail!(
            "launchctl load failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(())
}

fn launchd_remove(name: &str) {
    if !cfg!(target_os = "macos") {
        return;
    }
    let plist = launchd_plist_path(name);
    if plist.exists() {
        let _ = std::process::Command::new("launchctl")
            .args(["unload", plist.to_str().unwrap_or_default()])
            .output();
        let _ = std::fs::remove_file(&plist);
    }
}

/// Is the sidecar loaded in launchd right now?
fn launchd_loaded(name: &str) -> bool {
    if !cfg!(target_os = "macos") {
        return false;
    }
    std::process::Command::new("launchctl")
        .args(["list", &launchd_label(name)])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Which ENABLED ember publishes this public address, and its entry.
/// Paths are exclusive (install refuses a second claimant), so the
/// first match is the only one.
pub fn publisher_of(state: &AppState, path: &str) -> Option<(String, PublishEntry)> {
    for row in state.store.list_plugins().ok()? {
        if !row.enabled {
            continue;
        }
        let Ok(manifest) = serde_json::from_value::<Manifest>(row.manifest) else {
            continue;
        };
        if let Some(entry) = manifest.publish.into_iter().find(|p| p.path == path) {
            return Some((row.name, entry));
        }
    }
    None
}

/// Refuse an install whose public addresses another installed ember
/// already holds (enabled or not — a disabled claimant gets its path
/// back when re-enabled).
fn check_publish_free(state: &AppState, manifest: &Manifest) -> Result<()> {
    for row in state.store.list_plugins()? {
        if row.name == manifest.name {
            continue;
        }
        let Ok(other) = serde_json::from_value::<Manifest>(row.manifest) else {
            continue;
        };
        for p in &manifest.publish {
            if other.publish.iter().any(|o| o.path == p.path) {
                bail!(
                    "{} already publishes {} — only one ember may hold a public address",
                    row.name,
                    p.path
                );
            }
        }
    }
    Ok(())
}

/// Install (or upgrade) from a package directory. Blocking: call from
/// spawn_blocking. Returns (registry row, plaintext key or None on
/// re-key-less upgrade).
///
/// Who signed what it brings is only what this process checked
/// (`registry_client::verified_signer`: its own registry stage, or the
/// release proof an upload carried) — never a request's word.
pub fn install_from_dir(
    state: &AppState,
    src: &Path,
    granted_scopes: Option<Vec<String>>,
) -> Result<(hearthloom_core::store::PluginRow, Option<String>)> {
    let manifest = load_manifest(src)?;
    // A hosted node installs only what the registry verified in this
    // process (stage → install). The zip-upload and local-path routes
    // used to skip the cloud-eligible + countersignature checks that
    // registry staging enforces.
    if !crate::registry_client::unreviewed_install_allowed()
        && !crate::registry_client::is_verified_stage(src)
    {
        bail!(
            "this is a hosted node: it installs only embers reviewed through the registry, and \
             {} wasn't — the node's operator can allow unreviewed embers with \
             HEARTHLOOM_ALLOW_UNREVIEWED_EMBERS=1",
            manifest.name
        );
    }
    if let Some(req) = manifest.host_requirement() {
        let current = env!("CARGO_PKG_VERSION");
        if !version_satisfies(current, &req) {
            bail!(
                "{} needs hearthloom {req} (this node is {current}) — upgrade hearthloom first",
                manifest.name
            );
        }
    }
    check_publish_free(state, &manifest)?;
    let granted = granted_scopes.unwrap_or_else(|| manifest.scopes.clone());
    for scope in &granted {
        if !PLUGIN_ALLOWED_SCOPES.contains(&scope.as_str()) {
            bail!(
                "plugins may be granted only: {}",
                PLUGIN_ALLOWED_SCOPES.join(", ")
            );
        }
    }
    let name = manifest.name.clone();
    let actor = Actor::new("human:dashboard");
    // Ember-only grants (`mail.watch`, `mail.draft`,
    // `calendar.availability`) are held by the plugin row, not the key: the
    // surfaces read them from the row (mail_embers.rs, mail_drafts.rs, the
    // calendar handler).
    let key_scopes: Vec<String> = granted
        .iter()
        .filter(|s| hearthloom_core::store::API_KEY_SCOPES.contains(&s.as_str()))
        .cloned()
        .collect();
    // An ember that runs nothing and shows nothing — text only — takes no
    // key at all (0.5.102): it never calls the node.
    let keyless = key_scopes.is_empty() && granted.is_empty() && knowledge_only(&manifest, src);
    if key_scopes.is_empty() && !keyless {
        bail!(
            "{name} needs read, ingest or notify granted too: the mail and calendar permissions alone give its key nothing to hold"
        );
    }
    // what it brings besides a program, read whole before anything moves
    let contributions = read_contributions(&manifest, src)?;
    let signed_by = crate::registry_client::verified_signer(src);

    // Upgrade keeps the existing key (the sidecar's key file stays
    // valid); fresh install mints one.
    let existing = state.store.plugin(&name)?;
    let existing_row_present = existing.is_some();
    let (api_key_id, secret) = match existing {
        // text only now: a key it held goes
        Some(row) if keyless => {
            if !row.api_key_id.is_empty() {
                let _ = state.store.revoke_api_key(&actor, &row.api_key_id);
            }
            (String::new(), None)
        }
        None if keyless => (String::new(), None),
        // An upgrade keeps the key id and secret (the program's key file
        // stays valid) but the key may do exactly what was granted now:
        // narrower, or wider when the owner approved it (0.5.84 — before,
        // the key kept its first scopes whatever the upgrade granted).
        Some(row) if !row.api_key_id.is_empty() => {
            state
                .store
                .set_api_key_scopes(&actor, &row.api_key_id, &key_scopes)?;
            (row.api_key_id, None)
        }
        // a first install, or text only before and a program now
        _ => {
            let (row, secret) =
                state
                    .store
                    .create_api_key(&actor, &format!("plugin:{name}"), &key_scopes, None)?;
            (row.id, Some(secret))
        }
    };

    // Package lands under plugins/<name>/pkg (replaced whole on upgrade).
    // An upgrade stops the running program first — never swap a binary
    // under a live process, and the start below then runs the new one
    // (the supervisor's start is a no-op for an ember it already runs).
    let dir = plugin_dir(state, &name);
    let pkg = dir.join("pkg");
    if existing_row_present {
        sidecar_stop(&name);
    }
    // the version it replaces is kept, one back, for `ember rollback`
    // (only for an upgrade: a package left from before an uninstall is no
    // version of this install)
    let prev = dir.join(PREVIOUS_PKG);
    if pkg.exists() {
        if existing_row_present {
            if prev.exists() {
                std::fs::remove_dir_all(&prev)?;
            }
            std::fs::rename(&pkg, &prev)?;
        } else {
            std::fs::remove_dir_all(&pkg)?;
        }
    }
    copy_tree(src, &pkg)?;
    std::fs::create_dir_all(dir.join("data"))?;
    if let Some(secret) = &secret {
        let key_path = dir.join("key");
        std::fs::write(&key_path, secret)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&key_path, std::fs::Permissions::from_mode(0o600));
        }
    }

    let manifest_json: Value = serde_json::from_str(&std::fs::read_to_string(
        manifest_path(src).ok_or_else(|| anyhow!("manifest vanished mid-install"))?,
    )?)?;
    let sync = manifest.sync.clone().unwrap_or_else(|| "local-only".into());
    let row = state.store.install_plugin(
        &actor,
        &name,
        &manifest.version,
        &manifest_json,
        &granted,
        &api_key_id,
        &sync,
    )?;
    state
        .store
        .set_ember_contributions(&actor, &name, &contributions, signed_by.as_deref())?;

    // Placement gates: a local-placement ember can't even INSTALL on a
    // cloud node; otherwise the sidecar launches only where it belongs
    // (and the runner lease may still hold it back — see runner_tick).
    let cloud = crate::monitor::node_kind() == "cloud";
    if cloud && manifest.effective_placement() == "local" {
        // cleanup: the registry row was written; pull it back out
        let _ = state.store.uninstall_plugin(&actor, &name);
        bail!("{name} reads the user's own machine (placement: local) — it can't run on a hosted instance");
    }
    // who signed it, for the next update's consent (`signer_change`)
    if let Some(signer) = staged_signer(src) {
        if let Err(e) = record_signer(state, &name, signer) {
            tracing::warn!("couldn't record who signed {name}: {e:#}");
        }
    }
    if manifest.placement_allows_here() && lease_allows_launch(state, &manifest) {
        sidecar_start(state, &manifest)?;
    }
    Ok((row, secret))
}

/// Lines one text drops and the other adds, in order: `- old` / `+ new`
/// (enough to see what changed in a recipe or a skill).
fn line_diff(old: &str, new: &str) -> Vec<String> {
    let (a, b): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    // the lines both keep at either end aren't part of the change; what's
    // between is diffed line by line only while that stays small — two
    // texts of up to 64 KB can hold tens of thousands of lines each, and a
    // full table of them is gigabytes
    let head = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let tail = a[head..]
        .iter()
        .rev()
        .zip(b[head..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let (a, b) = (&a[head..a.len() - tail], &b[head..b.len() - tail]);
    let mut out = Vec::new();
    if a.len().saturating_mul(b.len()) > DIFF_CELLS {
        // too much changed to line up: what went, then what came
        out.extend(a.iter().map(|l| format!("- {l}")));
        out.extend(b.iter().map(|l| format!("+ {l}")));
    } else {
        // longest common subsequence, then walk it
        let w = b.len() + 1;
        let mut lcs = vec![0u32; (a.len() + 1) * w];
        for i in (0..a.len()).rev() {
            for j in (0..b.len()).rev() {
                lcs[i * w + j] = if a[i] == b[j] {
                    lcs[(i + 1) * w + j + 1] + 1
                } else {
                    lcs[(i + 1) * w + j].max(lcs[i * w + j + 1])
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < a.len() || j < b.len() {
            if i < a.len() && j < b.len() && a[i] == b[j] {
                i += 1;
                j += 1;
            } else if i < a.len() && (j == b.len() || lcs[(i + 1) * w + j] >= lcs[i * w + j + 1]) {
                // what went before what came, where either would do
                out.push(format!("- {}", a[i]));
                i += 1;
            } else {
                out.push(format!("+ {}", b[j]));
                j += 1;
            }
        }
    }
    if out.len() > DIFF_LINES {
        let more = out.len() - DIFF_LINES;
        out.truncate(DIFF_LINES);
        out.push(format!(
            "… and {more} more changed line(s): the whole new text is shown with it"
        ));
    }
    out
}

/// The most table cells a contribution diff lines up (a few MB); past it
/// the changed stretch is shown as removed, then added.
const DIFF_CELLS: usize = 1_000_000;
/// The most lines a contribution diff shows; the whole new text is beside it.
const DIFF_LINES: usize = 2_000;

/// `with_contributions` on the blocking pool: it reads the package from
/// disk and diffs text, never on a runtime thread.
pub async fn with_contributions_blocking(
    state: &AppState,
    changes: Changes,
    manifest: &Manifest,
    src: &Path,
) -> Result<(Changes, Vec<Value>)> {
    let (st, m, p) = (state.clone(), manifest.clone(), src.to_path_buf());
    crate::scoped::spawn_blocking(move || with_contributions(&st, changes, &m, &p)).await?
}

/// What a package's recipes and skills change against what `name` holds
/// now (none held for a first install), added to `changes`; and the
/// package's items as the consent screens show them, text in full. A
/// change to an item the owner ADOPTED needs review: its adoption ends with
/// the old text, and an unattended upgrade never takes that silently.
pub fn with_contributions(
    state: &AppState,
    mut changes: Changes,
    manifest: &Manifest,
    src: &Path,
) -> Result<(Changes, Vec<Value>)> {
    let new = read_contributions(manifest, src)?;
    let held = state.store.ember_contributions(Some(&manifest.name))?;
    let key = |kind: &str, item: &str| format!("{kind} {item}");
    let mut adopted_changed = Vec::new();
    for n in &new {
        let digest = hearthloom_core::recipe::digest(&n.body);
        match held.iter().find(|h| h.kind == n.kind && h.item == n.item) {
            None if changes.upgrade => changes.contributions_added.push(key(&n.kind, &n.item)),
            None => {}
            Some(h) if h.digest != digest => {
                if h.adopted() {
                    adopted_changed.push(key(&n.kind, &n.item));
                }
                changes.contributions_changed.push(json!({
                    "item": key(&n.kind, &n.item),
                    "adopted": h.adopted(),
                    // characters a reader can't see, shown (⟦U+…⟧)
                    "diff": line_diff(&h.body, &n.body)
                        .iter()
                        .map(|l| hearthloom_core::unseen::reveal(l))
                        .collect::<Vec<_>>(),
                }));
            }
            Some(_) => {}
        }
    }
    for h in &held {
        if !new.iter().any(|n| n.kind == h.kind && n.item == h.item) {
            changes.contributions_removed.push(key(&h.kind, &h.item));
        }
    }
    if changes.upgrade && !adopted_changed.is_empty() {
        changes.needs_review.push(format!(
            "text you adopted changed: {}",
            adopted_changed.join(", ")
        ));
    }
    if changes.upgrade {
        if let Some(why) = signer_change(
            installed_signer(state, &manifest.name).as_ref(),
            staged_signer(src).as_ref(),
        ) {
            changes.needs_review.push(why);
        }
    }
    let shown = new
        .iter()
        .map(|n| {
            json!({"kind": n.kind, "item": n.item, "title": n.title,
                   "body": hearthloom_core::unseen::reveal(&n.body),
                   "hidden": hearthloom_core::unseen::count(&n.body),
                   "digest": hearthloom_core::recipe::digest(&n.body)})
        })
        .collect();
    Ok((changes, shown))
}

/// WHO SIGNED EACH INSTALLED EMBER (0.5.103): the key fingerprint and
/// publisher of the last release signature this node checked for each
/// ember it installed — `embers.signers.<name>` = `{fingerprint, publisher}`. An install of a
/// package whose signature was checked replaces its entry; one without
/// (a sideload, a rollback — which needs review, `signer_change`) leaves
/// it, so the next signed update is still compared with the last signer
/// known. Node-local, like `plugins`
/// (`consolidation_state`).
pub const SIGNERS: &str = "embers.signers";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Signer {
    pub fingerprint: String,
    #[serde(default)]
    pub publisher: Option<String>,
}

/// One entry per ember (`embers.signers.<name>`): two installs at once
/// never write over each other's.
fn signer_key(name: &str) -> String {
    format!("{SIGNERS}.{name}")
}

/// The last checked signer of an installed ember, if any.
pub fn installed_signer(state: &AppState, name: &str) -> Option<Signer> {
    state
        .store
        .consolidation_state(&signer_key(name))
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str(&raw).ok())
}

/// Who signed a staged package, as this process checked it.
pub fn staged_signer(src: &Path) -> Option<Signer> {
    Some(Signer {
        fingerprint: crate::registry_client::verified_signer(src)?,
        publisher: crate::registry_client::verified_publisher(src),
    })
}

fn record_signer(state: &AppState, name: &str, signer: Signer) -> Result<()> {
    state
        .store
        .set_consolidation_state(&signer_key(name), &serde_json::to_string(&signer)?)
}

fn forget_signer(state: &AppState, name: &str) {
    // an empty value reads as no entry (`installed_signer` parses nothing)
    let _ = state.store.set_consolidation_state(&signer_key(name), "");
}

/// An update signed by another key, naming another publisher, or carrying
/// no checked signature at all, where the last release this node checked
/// for the ember was signed: worth the owner's eyes, never taken silently
/// (`needs_review`).
pub fn signer_change(was: Option<&Signer>, now: Option<&Signer>) -> Option<String> {
    let who = |s: &Signer| match &s.publisher {
        Some(p) => format!("{p} ({})", s.fingerprint),
        None => s.fingerprint.clone(),
    };
    let was = was?;
    let Some(now) = now else {
        // a sideload, a rollback, a package from an unsigned source
        return Some(format!(
            "the version you have was signed by {}; this one carries no signature this node checked",
            who(was)
        ));
    };
    if was.fingerprint != now.fingerprint {
        Some(format!(
            "it's signed with another key than the version you have: {} before, {} now",
            who(was),
            who(now)
        ))
    } else if was.publisher.is_some() && now.publisher.is_some() && was.publisher != now.publisher {
        Some(format!(
            "it names another publisher than the version you have: {} before, {} now",
            who(was),
            who(now)
        ))
    } else {
        None
    }
}

/// THE OWNER'S OWN PUBLISHER KEYS (0.5.102): the fingerprints of the
/// public keys the owner signs their own embers with. A recipe from an
/// ember whose release signature THIS NODE verified under one of them is the
/// owner's own words; any other ember's text is its publisher's, and a task
/// carrying it is tainted. Node-local (`consolidation_state`), changed only by the owner
/// with the vault open — it relaxes the taint rule.
pub const OWN_KEYS: &str = "embers.own_keys";

pub fn own_keys(state: &AppState) -> Vec<String> {
    state
        .store
        .consolidation_state(OWN_KEYS)
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

/// THE OWNER'S OWN PUBLISHER KEYS, by fingerprint: each entry is a key's
/// fingerprint (`ed25519:…`) or its public key (base64), stored as the
/// fingerprint — never a key id, which is only a publisher's name for it.
pub fn set_own_keys(state: &AppState, keys: &[String]) -> Result<()> {
    let mut keys: Vec<String> = keys
        .iter()
        .map(|k| {
            let k = k.trim();
            if crate::registry_client::is_fingerprint(k) {
                Ok(k.to_string())
            } else {
                crate::registry_client::key_fingerprint(k).ok_or_else(|| {
                    anyhow!(
                        "{k:?} is neither a public key (base64, 32 bytes) nor a key fingerprint (ed25519:…)"
                    )
                })
            }
        })
        .collect::<Result<_>>()?;
    keys.sort();
    keys.dedup();
    state
        .store
        .set_consolidation_state(OWN_KEYS, &serde_json::to_string(&keys)?)
}

/// Is this contribution the owner's own words (its release signature
/// verified, in this process, under one of their own publisher keys —
/// compared by the key's fingerprint)?
pub fn owners_own(state: &AppState, c: &hearthloom_core::store::Contribution) -> bool {
    c.signed_by
        .as_deref()
        .is_some_and(|k| own_keys(state).iter().any(|o| o == k))
}

/// A package that runs nothing and shows nothing: no program, no
/// dashboard pages, no public files, and no skill that carries scripts — only
/// text (recipes, skills). It may be installed with no key at all.
pub fn knowledge_only(manifest: &Manifest, src: &Path) -> bool {
    manifest.launch.is_empty()
        && manifest.ui.is_none()
        && manifest.publish.is_empty()
        && !manifest
            .contributes
            .skills
            .iter()
            .any(|s| match in_package(src, &s.path) {
                Ok(dir) => skill_has_code(&dir),
                // a skill that can't be read in the package isn't text
                Err(_) => true,
            })
}

/// Does a skill folder carry anything that runs — a `scripts/` folder, a
/// file marked executable, or one named as a program or script? A skill
/// that does isn't text (not knowledge-only, never handed to a run).
pub fn skill_has_code(dir: &Path) -> bool {
    const CODE: &[&str] = &[
        "sh", "bash", "zsh", "fish", "py", "js", "mjs", "cjs", "ts", "rb", "pl", "php", "ps1",
        "bat", "cmd", "exe", "bin", "so", "dylib", "dll", "jar", "app", "command",
    ];
    fn walk(dir: &Path, depth: usize) -> bool {
        if depth > 8 {
            return true;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return true;
        };
        for e in entries.flatten() {
            let path = e.path();
            let Ok(kind) = e.file_type() else {
                return true;
            };
            if kind.is_dir() {
                if e.file_name() == "scripts" || walk(&path, depth + 1) {
                    return true;
                }
            } else if kind.is_file() {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    if e.metadata()
                        .is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
                    {
                        return true;
                    }
                }
                let ext = path
                    .extension()
                    .and_then(|x| x.to_str())
                    .map(str::to_ascii_lowercase)
                    .unwrap_or_default();
                if CODE.contains(&ext.as_str()) {
                    return true;
                }
            } else {
                return true;
            }
        }
        false
    }
    walk(dir, 0)
}

/// Where a contribution's path leads in the package, refused unless it is
/// a clean relative path (`Manifest::validate`) reached through folders of
/// the package itself — no link on the way, so it can't lead out.
pub(crate) fn in_package(src: &Path, rel: &str) -> Result<PathBuf> {
    if safe_rel_path(rel).ok() != Some(rel) {
        bail!("{rel:?} isn't a path inside the package");
    }
    let mut at = src.to_path_buf();
    for part in rel.split('/') {
        at.push(part);
        let meta = std::fs::symlink_metadata(&at)
            .with_context(|| format!("{rel} isn't in the package"))?;
        if meta.file_type().is_symlink() {
            bail!("{rel} passes through a link in the package");
        }
    }
    Ok(at)
}

/// How many files a skill folder may hold, and how much in all.
const SKILL_FILES: usize = 200;
const SKILL_BYTES: u64 = 16 * 1024 * 1024;

fn read_limited(path: &Path) -> Result<String> {
    let meta = std::fs::symlink_metadata(path)
        .with_context(|| format!("{} isn't in the package", path.display()))?;
    if !meta.is_file() {
        bail!("{} isn't a plain file", path.display());
    }
    if meta.len() > CONTRIBUTION_BYTES {
        bail!(
            "{} is larger than {} KB",
            path.display(),
            CONTRIBUTION_BYTES / 1024
        );
    }
    Ok(std::fs::read_to_string(path)?)
}

/// A skill's text as the owner reviews it and its hash covers: SKILL.md,
/// then every other file of the folder with its size and sha256 (a changed
/// script is a changed skill).
pub(crate) fn skill_body(dir: &Path) -> Result<(String, String)> {
    use sha2::{Digest, Sha256};
    let skill = read_limited(&dir.join("SKILL.md"))?;
    let front = skill
        .strip_prefix("---")
        .and_then(|r| r.split_once("\n---"))
        .map(|(f, _)| f)
        .ok_or_else(|| {
            anyhow!(
                "{}: SKILL.md opens with a --- front matter block",
                dir.display()
            )
        })?;
    let field = |k: &str| {
        front.lines().find_map(|l| {
            l.trim()
                .strip_prefix(k)
                .and_then(|r| r.strip_prefix(':'))
                .map(|v| v.trim().trim_matches('"').to_string())
        })
    };
    let name = field("name")
        .filter(|n| !n.is_empty())
        .ok_or_else(|| anyhow!("{}: SKILL.md's front matter names no `name`", dir.display()))?;
    if field("description").is_none_or(|d| d.is_empty()) {
        bail!(
            "{}: SKILL.md's front matter has no `description`",
            dir.display()
        );
    }
    let mut files = Vec::new();
    // bounded: a skill is a few files of text, and this runs before the
    // owner has said yes to anything
    fn walk(root: &Path, dir: &Path, out: &mut Vec<PathBuf>, bytes: &mut u64) -> Result<()> {
        let mut entries: Vec<_> = std::fs::read_dir(dir)?.collect::<std::io::Result<_>>()?;
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let kind = e.file_type()?;
            if kind.is_dir() {
                walk(root, &e.path(), out, bytes)?;
            } else if kind.is_file() {
                *bytes += e.metadata()?.len();
                out.push(e.path().strip_prefix(root)?.to_path_buf());
            } else {
                bail!("{} holds a link or a special file", e.path().display());
            }
            if out.len() > SKILL_FILES || *bytes > SKILL_BYTES {
                bail!(
                    "{} holds more than {SKILL_FILES} files or {} MB",
                    root.display(),
                    SKILL_BYTES / (1024 * 1024)
                );
            }
        }
        Ok(())
    }
    walk(dir, dir, &mut files, &mut 0)?;
    let mut body = skill;
    let listed: Vec<String> = files
        .iter()
        .filter(|f| f.as_os_str() != "SKILL.md")
        .map(|f| {
            let bytes = std::fs::read(dir.join(f)).unwrap_or_default();
            format!(
                "{} ({} bytes, sha256 {:x})",
                f.display(),
                bytes.len(),
                Sha256::digest(&bytes)
            )
        })
        .collect();
    if !listed.is_empty() {
        body.push_str("\n\n[files in this skill]\n");
        body.push_str(&listed.join("\n"));
    }
    Ok((name, body))
}

/// What a package brings besides a program, read whole from its folder:
/// each recipe parsed (one that can't be read refuses the package), each
/// skill's SKILL.md and file list.
pub fn read_contributions(
    manifest: &Manifest,
    src: &Path,
) -> Result<Vec<hearthloom_core::store::ContributionIn>> {
    let mut out = Vec::new();
    for c in &manifest.contributes.recipes {
        let body = read_limited(&in_package(src, &c.path)?)?;
        hearthloom_core::recipe::Recipe::parse(&body, hearthloom_core::store::ACTION_CLASSES)
            .map_err(|e| anyhow!("the recipe {} can't be read: {e:#}", c.path))?;
        let stem = Path::new(&c.path)
            .file_stem()
            .map(|s| s.to_string_lossy().replace(['-', '_'], " "))
            .unwrap_or_else(|| c.path.clone());
        out.push(hearthloom_core::store::ContributionIn {
            kind: "recipe".into(),
            item: c.path.clone(),
            title: stem,
            body,
        });
    }
    for c in &manifest.contributes.skills {
        let (name, body) = skill_body(&in_package(src, &c.path)?)?;
        out.push(hearthloom_core::store::ContributionIn {
            kind: "skill".into(),
            item: c.path.clone(),
            title: name,
            body,
        });
    }
    Ok(out)
}

/// Where the version an upgrade replaced is kept (one back).
pub const PREVIOUS_PKG: &str = "pkg.prev";

/// THE VERSION BEFORE, staged to install again (`ember rollback`): a copy
/// of the kept package in a staging folder of its own, installed through the
/// same consent and install as any package from a folder — never in place.
/// A rollback is nobody's signed release: what it brings counts as its
/// publisher's words, the owner's own key aside (nothing here verified it).
pub fn stage_previous(state: &AppState, name: &str) -> Result<PathBuf> {
    if !plain_relative(Path::new(name)) || name.contains('/') {
        bail!("{name:?} isn't an ember's name");
    }
    state
        .store
        .plugin(name)?
        .ok_or_else(|| anyhow!("no installed ember {name:?}"))?;
    let prev = plugin_dir(state, name).join(PREVIOUS_PKG);
    if !prev.is_dir() {
        bail!("{name} keeps no earlier version (only an upgrade made here keeps one)");
    }
    let staging_root = plugins_root(state).join(".staging");
    sweep_staging(&staging_root);
    let staged = staging_root.join(format!("rollback-{}", uuid::Uuid::new_v4().simple()));
    let made = copy_tree(&prev, &staged).and_then(|_| load_manifest(&staged).map(|_| ()));
    if let Err(e) = made {
        let _ = std::fs::remove_dir_all(&staged);
        return Err(e);
    }
    Ok(staged)
}

/// The embers `ember update` leaves as they are (node-local, the owner's).
pub const PINNED: &str = "embers.pinned";

pub fn pinned(state: &AppState) -> Vec<String> {
    state
        .store
        .consolidation_state(PINNED)
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

pub fn set_pinned(state: &AppState, name: &str, pin: bool) -> Result<Vec<String>> {
    let mut list = pinned(state);
    list.retain(|n| n != name);
    if pin {
        state
            .store
            .plugin(name)?
            .ok_or_else(|| anyhow!("no installed ember {name:?}"))?;
        list.push(name.to_string());
        list.sort();
    }
    state
        .store
        .set_consolidation_state(PINNED, &serde_json::to_string(&list)?)?;
    Ok(list)
}

/// Uninstall: stop + remove the unit, revoke the key (and any live UI
/// tokens), drop the registry row. The data dir is REPORTED, never
/// deleted — it's the user's.
pub fn uninstall(state: &AppState, name: &str) -> Result<PathBuf> {
    let row = state
        .store
        .plugin(name)?
        .ok_or_else(|| anyhow!("no installed plugin {name:?}"))?;
    sidecar_stop(name);
    let actor = Actor::new("human:dashboard");
    if !row.api_key_id.is_empty() {
        let _ = state.store.revoke_api_key(&actor, &row.api_key_id);
    }
    revoke_ui_tokens(state, name);
    // its mail watches and queue go with it (the removal syncs)
    let _ = state.store.mail_watches_forget(&actor, name);
    state.store.uninstall_plugin(&actor, name)?;
    // the version kept for a rollback, and a pin, go with it
    let _ = std::fs::remove_dir_all(plugin_dir(state, name).join(PREVIOUS_PKG));
    let _ = set_pinned(state, name, false);
    // and who signed it: a later install of the name starts afresh
    forget_signer(state, name);
    Ok(plugin_dir(state, name).join("data"))
}

pub fn set_enabled(state: &AppState, name: &str, enabled: bool) -> Result<()> {
    let row = state
        .store
        .plugin(name)?
        .ok_or_else(|| anyhow!("no installed plugin {name:?}"))?;
    // a hosted instance never runs a version its registry blocked
    if enabled
        && crate::monitor::node_kind() == "cloud"
        && crate::registry_client::is_blocked(state, name, &row.version)
    {
        bail!(
            "the registry blocked {name} {}: it can't be switched on here",
            row.version
        );
    }
    if !enabled {
        // Stop FIRST: the program gets SIGTERM while its key still
        // works, so its last flush lands (a disabled ember's key is
        // refused — plugin_for_key binds enabled rows only).
        sidecar_stop(name);
    }
    state
        .store
        .set_plugin_enabled(&Actor::new("human:dashboard"), name, enabled)?;
    if enabled {
        let manifest: Manifest = serde_json::from_value(row.manifest)?;
        if manifest.placement_allows_here() && lease_allows_launch(state, &manifest) {
            sidecar_start(state, &manifest)?;
        }
    } else {
        revoke_ui_tokens(state, name);
    }
    Ok(())
}

/// Revoke any live ephemeral UI tokens for a plugin (minted as
/// `plugin-ui:<name>` — see the ui-token handler).
fn revoke_ui_tokens(state: &AppState, name: &str) {
    let actor = Actor::new("human:dashboard");
    if let Ok(keys) = state.store.list_api_keys() {
        for key in keys {
            if key.name == format!("plugin-ui:{name}") && key.revoked_at.is_none() {
                let _ = state.store.revoke_api_key(&actor, &key.id);
            }
        }
    }
}

/// Which plugin does this verified key belong to, if any? Sidecar keys
/// bind through the registry row; ephemeral UI tokens bind by name.
pub fn plugin_for_claims(
    state: &AppState,
    claims: &hearthloom_core::store::ApiKeyClaims,
) -> Option<String> {
    if let Ok(Some(name)) = state.store.plugin_for_key(&claims.id) {
        return Some(name);
    }
    let name = claims.name.strip_prefix("plugin-ui:")?;
    match state.store.plugin(name) {
        Ok(Some(row)) if row.enabled => Some(name.to_string()),
        _ => None,
    }
}

/// What an ember's `read` key reaches: the record's read routes, by
/// prefix (`under`). Keep it to reading the record — search, recall and
/// traverse, entities and episodes, the timeline and its views, the Desk
/// (tasks, notes, goals, templates, Projects), the self-model, metrics and
/// the ingest audit. Never an owner surface: agents, orders, boards, Ask,
/// keys, export, sync, peers, the node list, the mutations log, mail, the
/// calendar, mounted sources, sharing and friends, retirements, repairs,
/// review queues, spend.
pub const EMBER_READABLE: &[&str] = &[
    "/v1/search",
    "/v1/recall",
    "/v1/traverse",
    "/v1/entity",
    "/v1/entities",
    "/v1/episode",
    "/v1/timeline",
    "/v1/onthisday",
    "/v1/ribbons",
    "/v1/galaxy",
    "/v1/atlas",
    "/v1/browse",
    "/v1/connections",
    "/v1/relationships",
    "/v1/stats",
    "/v1/version",
    "/v1/health",
    "/v1/metrics",
    "/v1/exercises",
    "/v1/portrait",
    "/v1/selfmodel",
    "/v1/opportunities",
    "/v1/resolve",
    "/v1/intents",
    "/v1/tasks",
    "/v1/notes",
    "/v1/templates",
    "/v1/projects",
    "/v1/ingest/status",
    "/v1/ingest/recent",
];

/// Inside a readable prefix, still not an ember's.
pub const EMBER_UNREADABLE_WITHIN: &[&str] = &[
    "/v1/notes/vaulted",
    // the journal's copies of deleted tasks and the vault's counts per
    // origin: the owner's (their handlers check, 0.5.102)
    "/v1/tasks/deleted",
    "/v1/notes/origins",
    // what agents and apps suggest to the owner (the handlers check)
    "/v1/tasks/proposals",
];

/// `path` is `prefix` or below it, on a segment boundary (`/v1/notes`
/// covers `/v1/notes/x`, never `/v1/notesx`).
fn under(path: &str, prefix: &str) -> bool {
    path.strip_prefix(prefix)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// THE DEFAULT-DENY TABLE. A plugin-bound key reaches exactly this —
/// its scopes are the ceiling, the vault stays WILL-ENFORCE beneath.
/// Everything not listed answers 403. Grows with the scope list, in
/// code, reviewably.
pub fn plugin_route_allowed(path: &str, method: &str, scopes: &[String]) -> bool {
    // Every registered plugin key, regardless of scopes:
    if path.starts_with("/v1/plugins/self/") {
        return true;
    }
    if path == "/v1/bus/stream" && method == "GET" {
        return true; // event HINTS only; every fetch re-checks scope
    }
    let has = |s: &str| scopes.iter().any(|x| x == s);
    if has("ingest")
        && method == "POST"
        && (path == "/v1/ingest"
            // a vehicle's drives into the movement layer (the handler
            // refuses the person's own movement from an ember)
            || path == "/v1/ingest/movement"
            || path == "/v1/sources/virtual"
            || (path.starts_with("/v1/sources/virtual/") && path.ends_with("/promote")))
    {
        return true;
    }
    if has("notify") && method == "POST" && path == "/v1/notifications" {
        return true;
    }
    if has("read") && method == "GET" {
        // THE READ SURFACE IS AN ALLOW LIST (0.5.102): the record's own
        // read routes, named here. A route not listed — every new one, an
        // owner view, a review queue, the mutations log, Ask's history, the
        // node list, sharing — is out of an ember's reach until someone
        // decides it belongs. The vault guard still filters private
        // beneath every listed one.
        return EMBER_READABLE.iter().any(|p| under(path, p))
            && !EMBER_UNREADABLE_WITHIN.iter().any(|p| under(path, p));
    }
    false
}

/// The pages a manifest puts in the dashboard, as `placement: page` (one
/// nav entry, then each list's entries) — what an upgrade adds or drops.
fn ui_pages(manifest: &Manifest) -> Vec<String> {
    let Some(ui) = &manifest.ui else {
        return vec![];
    };
    let page = |v: &Value| v.get("page").and_then(|p| p.as_str()).map(String::from);
    let mut out = Vec::new();
    if let Some(p) = ui.get("nav").and_then(page) {
        out.push(format!("nav: {p}"));
    }
    for list in ["visualize", "hamburger", "desk", "card"] {
        for item in ui
            .get(list)
            .and_then(|v| v.as_array())
            .into_iter()
            .flatten()
        {
            if let Some(p) = page(item) {
                out.push(format!("{list}: {p}"));
            }
        }
    }
    out
}

/// What installing `new` changes in what an ember may do or show, against
/// the version installed now (none for a first install): the ONE
/// comparison every consent screen shows — the CLI's path and registry
/// installs, its updates, and the dashboard's. `needs_review` lists what no
/// unattended upgrade takes (`--yes` alone): a program where the installed
/// version ran none here, and files it would publish that it didn't.
/// Scopes it asks for beyond what it holds are withheld by the callers'
/// own grant rule. A changed program FILE is an ordinary upgrade (that is
/// what a new version is); a new program is new reach into the machine.
#[derive(Debug, Default, Clone, PartialEq, serde::Serialize)]
pub struct Changes {
    pub upgrade: bool,
    pub scopes_added: Vec<String>,
    pub scopes_removed: Vec<String>,
    pub new_program: bool,
    pub program_removed: bool,
    pub publish_added: Vec<String>,
    pub publish_removed: Vec<String>,
    pub pages_added: Vec<String>,
    pub pages_removed: Vec<String>,
    /// Recipes and skills (`kind item`): new, gone, or with other text —
    /// each changed one with a line diff of its text.
    pub contributions_added: Vec<String>,
    pub contributions_removed: Vec<String>,
    pub contributions_changed: Vec<Value>,
    pub needs_review: Vec<String>,
}

pub fn changes(installed: Option<&hearthloom_core::store::PluginRow>, new: &Manifest) -> Changes {
    let Some(row) = installed else {
        return Changes::default();
    };
    let mut out = Changes {
        upgrade: true,
        ..Changes::default()
    };
    let held = &row.granted_scopes;
    out.scopes_added = new
        .scopes
        .iter()
        .filter(|s| !held.contains(s))
        .cloned()
        .collect();
    out.scopes_removed = held
        .iter()
        .filter(|s| !new.scopes.contains(s))
        .cloned()
        .collect();
    let old: Manifest = match serde_json::from_value(row.manifest.clone()) {
        Ok(m) => m,
        Err(_) => {
            // fail closed: what it held can't be told, so nothing it adds
            // can be told apart from what it had
            out.needs_review
                .push("the installed version's manifest can't be read".into());
            return out;
        }
    };
    // a program it runs HERE: a launch entry for this machine, and a
    // placement that lets it run on this node (`install_from_dir` starts
    // one only so) — a `cloud` ember carrying a Mac binary runs nothing on
    // the Mac until its placement changes
    let ran = launch_entry(&old).is_some() && old.placement_allows_here();
    let runs = launch_entry(new).is_some() && new.placement_allows_here();
    out.new_program = runs && !ran;
    out.program_removed = ran && !runs;
    let paths = |m: &Manifest| m.publish.iter().map(|p| p.path.clone()).collect::<Vec<_>>();
    let (had, has) = (paths(&old), paths(new));
    out.publish_added = has.iter().filter(|p| !had.contains(p)).cloned().collect();
    out.publish_removed = had.iter().filter(|p| !has.contains(p)).cloned().collect();
    let (had, has) = (ui_pages(&old), ui_pages(new));
    out.pages_added = has.iter().filter(|p| !had.contains(p)).cloned().collect();
    out.pages_removed = had.iter().filter(|p| !has.contains(p)).cloned().collect();
    if out.new_program {
        out.needs_review
            .push("it now runs a program on this machine".into());
    }
    if !out.publish_added.is_empty() {
        out.needs_review.push(format!(
            "it now publishes files anyone can read: {}",
            out.publish_added.join(", ")
        ));
    }
    out
}

/// The chrome contributions of enabled plugins, shaped for app.js:
/// nav entries, Visualize items, hamburger items, Desk widgets. Pages
/// resolve to /plugins/<name>/ui/<page> inside the sandbox host.
pub fn ui_contributions(state: &AppState) -> Result<Value> {
    let mut nav = Vec::new();
    let mut visualize = Vec::new();
    let mut hamburger = Vec::new();
    let mut desk = Vec::new();
    let mut card = Vec::new();
    let cloud = crate::monitor::node_kind() == "cloud";
    for row in state.store.list_plugins()? {
        if !row.enabled {
            continue;
        }
        let manifest: Manifest = match serde_json::from_value(row.manifest.clone()) {
            Ok(m) => m,
            Err(_) => continue,
        };
        if manifest.effective_placement() == "local" && cloud {
            continue;
        }
        let Some(ui) = &manifest.ui else { continue };
        let entry = |v: &Value| -> Option<Value> {
            let label = v.get("label")?.as_str()?;
            let page = v.get("page")?.as_str()?;
            if page.contains("..") || page.starts_with('/') {
                return None;
            }
            Some(json!({
                "plugin": row.name,
                "label": label,
                "page": page,
                "height": v.get("height").and_then(|h| h.as_i64()),
                // the host mounts the core Dial above the sandbox and
                // streams {from,to} in — embers never import dial.js
                "dial": v.get("dial").and_then(|d| d.as_bool()).unwrap_or(false),
            }))
        };
        if let Some(n) = ui.get("nav").and_then(entry) {
            nav.push(n); // one top-nav entry per plugin, by shape
        }
        for (list, out) in [
            ("visualize", &mut visualize),
            ("hamburger", &mut hamburger),
            ("desk", &mut desk),
            ("card", &mut card),
        ] {
            if let Some(items) = ui.get(list).and_then(|v| v.as_array()) {
                out.extend(items.iter().filter_map(entry));
            }
        }
    }
    Ok(json!({
        "nav": nav, "visualize": visualize, "hamburger": hamburger, "desk": desk,
        // links rendered ON the ember's own Integrations card — the
        // right home for a view that shouldn't crowd the chrome
        "card": card,
    }))
}

/// Zip a package folder in memory (what `hearthloom ember install <folder>`
/// uploads): every regular file under `dir`, relative paths, deflated.
/// Hidden files and folders (`.git`, `.DS_Store`) are left out.
/// A file name that holds a private key by convention (`ember.key`, a
/// `.p12`): `pack_dir` refuses to ship one (and a `.pem` holding a private
/// key, `is_private_pem`).
pub fn is_key_file(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    [".key", ".p8", ".p12", ".pfx"]
        .iter()
        .any(|ext| name.ends_with(ext))
}

/// A `.pem` holding a private key (a certificate alone is public).
fn is_private_pem(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("pem"))
        && std::fs::read(path)
            .map(|b| String::from_utf8_lossy(&b).contains("PRIVATE KEY"))
            .unwrap_or(true)
}

pub fn pack_dir(dir: &Path) -> Result<Vec<u8>> {
    use std::io::Write;
    fn walk(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
        let mut entries: Vec<_> = std::fs::read_dir(dir)?.collect::<std::io::Result<_>>()?;
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let name = entry.file_name();
            if name.to_string_lossy().starts_with('.') {
                continue;
            }
            let kind = entry.file_type()?;
            if kind.is_dir() {
                walk(root, &entry.path(), out)?;
            } else if kind.is_file() {
                let rel = entry.path().strip_prefix(root)?.to_path_buf();
                // a private key never ships in a package
                if is_key_file(&name.to_string_lossy()) || is_private_pem(&entry.path()) {
                    bail!(
                        "{} looks like a private key file — move it out of the package folder (a package is public)",
                        rel.display()
                    );
                }
                out.push(rel);
            }
        }
        Ok(())
    }
    let mut files = Vec::new();
    walk(dir, dir, &mut files)?;
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for rel in files {
        let full = dir.join(&rel);
        #[cfg(unix)]
        let mode = {
            use std::os::unix::fs::PermissionsExt;
            std::fs::metadata(&full)?.permissions().mode()
        };
        #[cfg(not(unix))]
        let mode = 0o644;
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .unix_permissions(mode);
        writer.start_file(rel.to_string_lossy().replace('\\', "/"), options)?;
        writer.write_all(&std::fs::read(&full)?)?;
    }
    Ok(writer.finish()?.into_inner())
}

/// How long a staged package waits for its install: one never installed
/// (the owner said no, a script stopped) is swept after this.
const STAGED_KEEP: std::time::Duration = std::time::Duration::from_secs(60 * 60);

/// Remove staged packages older than `STAGED_KEEP` (each stage sweeps).
fn sweep_staging(root: &Path) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > STAGED_KEEP);
        if old && entry.file_type().is_ok_and(|k| k.is_dir()) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// Extract an uploaded package zip into plugins/.staging/<uuid>/ and
/// return the directory holding the manifest (the zip may nest one
/// top-level folder). Blocking: call from spawn_blocking. Staged packages
/// older than an hour are swept first: an upload the owner then declined
/// leaves nothing behind for long.
pub fn stage_zip(state: &AppState, bytes: &[u8]) -> Result<PathBuf> {
    let staging_root = plugins_root(state).join(".staging");
    sweep_staging(&staging_root);
    let staging = staging_root.join(uuid::Uuid::new_v4().simple().to_string());
    std::fs::create_dir_all(&staging)?;
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes))?;
    for i in 0..archive.len() {
        let mut file = archive.by_index(i)?;
        let Some(rel) = file.enclosed_name() else {
            continue;
        }; // traversal-safe
        let out = staging.join(rel);
        if file.is_dir() {
            std::fs::create_dir_all(&out)?;
        } else {
            if let Some(parent) = out.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let mut w = std::fs::File::create(&out)?;
            std::io::copy(&mut file, &mut w)?;
        }
    }
    if manifest_path(&staging).is_some() {
        return Ok(staging);
    }
    // one nested top-level dir is the common zip shape — one, never a
    // choice between several (`manifest_from_zip` reads the same one)
    let mut nested = Vec::new();
    for entry in std::fs::read_dir(&staging)? {
        let path = entry?.path();
        if path.is_dir() && manifest_path(&path).is_some() {
            nested.push(path);
        }
    }
    match nested.len() {
        1 => Ok(nested.remove(0)),
        0 => bail!("the zip has no hearthember.json at its root"),
        _ => bail!("the zip has a manifest in more than one top-level folder"),
    }
}

/// A package zip's manifest, parsed and validated, read straight from the
/// archive: at its root, or in one top-level folder (the shapes
/// `stage_zip` accepts). For signing a release (`hearthloom ember sign`),
/// where nothing is unpacked.
pub fn manifest_from_zip(bytes: &[u8]) -> Result<Manifest> {
    use std::io::Read;
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes))?;
    let mut found: Option<(usize, usize, usize)> = None; // (depth, name rank, index)
    let mut folders = std::collections::BTreeSet::new();
    for i in 0..archive.len() {
        let file = archive.by_index(i)?;
        if file.is_dir() {
            continue;
        }
        let Some(rel) = file.enclosed_name() else {
            continue;
        };
        let depth = rel.components().count().saturating_sub(1);
        let name = rel.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let Some(rank) = MANIFEST_NAMES.iter().position(|m| *m == name) else {
            continue;
        };
        if depth == 1 {
            if let Some(top) = rel.components().next() {
                folders.insert(top.as_os_str().to_os_string());
            }
        }
        if depth <= 1 && found.is_none_or(|(d, r, _)| (depth, rank) < (d, r)) {
            found = Some((depth, rank, i));
        }
    }
    // with no manifest at the root, exactly one folder may hold one — the
    // shape `stage_zip` installs; more would leave which one in doubt
    if found.is_some_and(|(d, _, _)| d == 1) && folders.len() > 1 {
        bail!("the zip has a manifest in more than one top-level folder");
    }
    let (_, _, index) =
        found.ok_or_else(|| anyhow!("the zip has no hearthember.json at its root"))?;
    let mut raw = String::new();
    archive
        .by_index(index)?
        .take(1024 * 1024)
        .read_to_string(&mut raw)
        .context("its hearthember.json isn't readable text")?;
    let manifest: Manifest =
        serde_json::from_str(&raw).context("its hearthember.json didn't parse")?;
    manifest.validate()?;
    Ok(manifest)
}

/// Path-traversal guard for plugin file storage: a clean relative path
/// under data/files/. Rejects absolute paths, .., empty, and dotfiles
/// at the root (the `key` file lives beside data/).
pub fn safe_rel_path(rel: &str) -> Result<&str> {
    let rel = rel.trim_start_matches('/');
    if rel.is_empty()
        || rel.len() > 512
        || rel
            .split('/')
            .any(|seg| seg.is_empty() || seg == "." || seg == ".." || seg.starts_with('.'))
    {
        bail!("invalid storage path {rel:?}");
    }
    Ok(rel)
}

/* ————— ember secrets: sealed at rest, never exported, never mirrored —————
plugins/<name>/secrets/<key>.sealed, sealed by core secrets::seal_node
(master key, else this node's key file). The SIDECAR reads values
back; the ember's UI page can set/list/delete but never read (a page
is a less-trusted surface than the binary the user installed). */

pub const SECRET_MAX_BYTES: usize = 64 * 1024;

fn secrets_dir(state: &AppState, name: &str) -> PathBuf {
    plugin_dir(state, name).join("secrets")
}

/// Secret names: 1-64 of [a-z0-9_.-], no leading dot. `__`-prefixed
/// names are daemon-written (the OAuth callback); embers read them.
pub fn valid_secret_name(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 64
        && !key.starts_with('.')
        && key
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '.' | '-'))
}

pub fn secret_put(state: &AppState, name: &str, key: &str, value: &[u8]) -> Result<()> {
    if !valid_secret_name(key) {
        bail!("secret names are 1-64 chars of [a-z0-9_.-]");
    }
    if value.len() > SECRET_MAX_BYTES {
        bail!("secrets cap at 64KB");
    }
    let sealed = hearthloom_core::secrets::seal_node(state.home.root(), value)?;
    let dir = secrets_dir(state, name);
    std::fs::create_dir_all(&dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    }
    // write-then-rename: a crash never leaves half a sealed file
    let tmp = dir.join(format!(".{key}.tmp"));
    std::fs::write(&tmp, &sealed)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
    }
    std::fs::rename(&tmp, dir.join(format!("{key}.sealed")))?;
    Ok(())
}

pub fn secret_get(state: &AppState, name: &str, key: &str) -> Result<Option<Vec<u8>>> {
    if !valid_secret_name(key) {
        return Ok(None);
    }
    let path = secrets_dir(state, name).join(format!("{key}.sealed"));
    let Ok(sealed) = std::fs::read(&path) else {
        return Ok(None);
    };
    Ok(Some(hearthloom_core::secrets::unseal_node(
        state.home.root(),
        &sealed,
    )?))
}

pub fn secret_delete(state: &AppState, name: &str, key: &str) -> bool {
    valid_secret_name(key)
        && std::fs::remove_file(secrets_dir(state, name).join(format!("{key}.sealed"))).is_ok()
}

/// Names + when each was set — never values.
pub fn secret_list(state: &AppState, name: &str) -> Vec<Value> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(secrets_dir(state, name)) else {
        return out;
    };
    for entry in entries.flatten() {
        let file = entry.file_name().to_string_lossy().into_owned();
        let Some(key) = file.strip_suffix(".sealed") else {
            continue;
        };
        let set_at = entry
            .metadata()
            .ok()
            .and_then(|m| m.modified().ok())
            .map(|t| {
                chrono::DateTime::<chrono::Utc>::from(t)
                    .format("%Y-%m-%dT%H:%M:%SZ")
                    .to_string()
            });
        out.push(json!({"key": key, "set_at": set_at}));
    }
    out.sort_by(|a, b| a["key"].as_str().cmp(&b["key"].as_str()));
    out
}

/* ————— the OAuth callback relay —————
A third-party sign-in needs a public HTTPS redirect address; an
ember has none of its own (it's a process behind the daemon). So the
daemon answers `/plugins/<name>/oauth/callback` for it:
1. the ember registers a PENDING sign-in {state, authorize_url} via
   /v1/plugins/self/oauth/pending (its page or its sidecar);
2. the dashboard opens exactly that authorize_url (an ember page is
   a sandboxed iframe without popups — it asks the shell, and the
   shell opens only the URL the daemon holds);
3. the provider redirects back with ?code&state; the daemon checks
   the state (single use, expiring), seals the code as the ember's
   `__oauth_code` secret, and touches the bus;
4. the sidecar takes the code ONCE (/v1/plugins/self/oauth/take)
   and exchanges it with its client secret.
Pending sign-ins live in memory on the node the redirect address
points at — start sign-in from that node's dashboard. */

pub struct PendingOAuth {
    pub state: String,
    pub authorize_url: String,
    pub expires: std::time::Instant,
}

fn oauth_pending() -> &'static std::sync::Mutex<std::collections::HashMap<String, PendingOAuth>> {
    static MAP: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<String, PendingOAuth>>,
    > = std::sync::OnceLock::new();
    MAP.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

/// Register (or replace) an ember's pending sign-in.
pub fn oauth_register(name: &str, state: &str, authorize_url: &str, ttl_secs: u64) -> Result<()> {
    if state.len() < 16 || state.len() > 256 || !state.chars().all(|c| c.is_ascii_graphic()) {
        bail!("state must be 16-256 printable characters (use a random value)");
    }
    let url =
        reqwest::Url::parse(authorize_url).map_err(|_| anyhow!("authorize_url isn't a URL"))?;
    if url.scheme() != "https" || url.host_str().is_none() {
        bail!("authorize_url must be an https address");
    }
    if !url.query_pairs().any(|(k, v)| k == "state" && v == state) {
        bail!("authorize_url must carry the same state parameter");
    }
    let ttl = ttl_secs.clamp(60, 3600);
    oauth_pending().lock().unwrap().insert(
        name.to_string(),
        PendingOAuth {
            state: state.to_string(),
            authorize_url: authorize_url.to_string(),
            expires: std::time::Instant::now() + std::time::Duration::from_secs(ttl),
        },
    );
    Ok(())
}

/// The authorize URL the dashboard may open for this ember, if a
/// sign-in is pending and fresh.
pub fn oauth_authorize_url(name: &str) -> Option<String> {
    let map = oauth_pending().lock().unwrap();
    map.get(name)
        .filter(|p| p.expires > std::time::Instant::now())
        .map(|p| p.authorize_url.clone())
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Consume the pending sign-in when `state` matches (single use).
pub fn oauth_consume(name: &str, state: &str) -> bool {
    let mut map = oauth_pending().lock().unwrap();
    let ok = map.get(name).is_some_and(|p| {
        p.expires > std::time::Instant::now() && ct_eq(p.state.as_bytes(), state.as_bytes())
    });
    if ok {
        map.remove(name);
    }
    ok
}

/* ————— the single-runner lease (peered setups) —————
A mirror-sync'd ember with a sidecar must run in ONE place across a
pair — two samplers double-ingest and fight over state. The lease
is a reserved `__runner` key in the ember's own MIRRORED KV (it
replicates over the existing /v1/sync/plugins leg): the running
node heartbeats {node, ts}; a peer seeing a fresh foreign lease
holds its sidecar back, and takes over when the lease goes stale
(>10 min — the LLM-delegation take-the-role-back shape). Plugin
self-storage rejects `__`-prefixed keys, so an ember can't forge
its own lease. */

pub const RUNNER_KEY: &str = "__runner";
const LEASE_STALE_SECS: i64 = 600;

fn node_id() -> String {
    let host = std::process::Command::new("hostname")
        .arg("-s")
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "node".into());
    format!("{}:{host}", crate::monitor::node_kind())
}

fn lease_of(state: &AppState, name: &str) -> Option<(String, String)> {
    let raw = state.store.plugin_kv_get(name, RUNNER_KEY).ok()??;
    let v: Value = serde_json::from_str(&raw).ok()?;
    Some((
        v.get("node")?.as_str()?.to_string(),
        v.get("ts")?.as_str()?.to_string(),
    ))
}

fn lease_fresh(ts: &str) -> bool {
    chrono::DateTime::parse_from_rfc3339(ts)
        .map(|t| {
            (chrono::Utc::now() - t.with_timezone(&chrono::Utc)).num_seconds() < LEASE_STALE_SECS
        })
        .unwrap_or(false)
}

/// Does an ember need the lease at all? Only mirror-sync'd sidecars —
/// everything else runs wherever it's installed.
fn needs_lease(manifest: &Manifest, sync: &str) -> bool {
    sync == "mirror"
        && !manifest.launch.is_empty()
        && manifest.runner.as_deref() != Some("per-node")
}

/// Checked at install/enable: don't launch over a fresh foreign lease.
fn lease_allows_launch(state: &AppState, manifest: &Manifest) -> bool {
    let row = match state.store.plugin(&manifest.name) {
        Ok(Some(r)) => r,
        _ => return true, // not registered yet (install path) — tick sorts it out
    };
    if !needs_lease(manifest, &row.sync) {
        return true;
    }
    !matches!(lease_of(state, &manifest.name),
        Some((node, ts)) if node != node_id() && lease_fresh(&ts))
}

/// One lease pass over every enabled ember — called every ~60s from
/// the monitor loop (already on the blocking pool). Claims/refreshes
/// where this node runs the sidecar; stands down when a peer holds a
/// fresh lease; takes over when it goes stale.
pub fn runner_tick(state: &AppState) {
    let rows = match state.store.list_plugins() {
        Ok(r) => r,
        Err(_) => return,
    };
    for row in rows.into_iter().filter(|r| r.enabled) {
        let manifest: Manifest = match serde_json::from_value(row.manifest.clone()) {
            Ok(m) => m,
            Err(_) => continue,
        };
        if !needs_lease(&manifest, &row.sync) {
            continue;
        }
        let can_run_here = manifest.placement_allows_here() && launch_entry(&manifest).is_some();
        let me = node_id();
        let lease = lease_of(state, &row.name);
        let foreign_fresh = matches!(&lease, Some((node, ts)) if *node != me && lease_fresh(ts));
        let running = sidecar_running(&row.name);
        if foreign_fresh {
            if running {
                tracing::info!(
                    "ember {}: standing down — running on {}",
                    row.name,
                    lease.as_ref().map(|(n, _)| n.as_str()).unwrap_or("peer")
                );
                sidecar_stop(&row.name);
            }
            continue;
        }
        if !can_run_here {
            continue; // nobody home to run it; leave the lease for a node that can
        }
        // claim/refresh, then make sure it's actually up
        let _ = state.store.plugin_kv_set(
            &row.name,
            RUNNER_KEY,
            &json!({"node": me, "ts": hearthloom_core::time::now_utc()}).to_string(),
        );
        if !running {
            let _ = sidecar_start(state, &manifest);
        }
    }
}

#[cfg(test)]
mod handshake_warning_tests {
    #[test]
    fn test_pages_with_their_own_message_listener_are_flagged() {
        let tmp = tempfile::tempdir().unwrap();
        let ui = tmp.path().join("ui");
        std::fs::create_dir_all(ui.join("js")).unwrap();
        std::fs::write(
            ui.join("index.html"),
            "<script src=\"/assets/ember.js\"></script><script>window.hearth.then(() => {});</script>",
        )
        .unwrap();
        std::fs::write(
            ui.join("js/old.js"),
            "addEventListener( 'message', (ev) => {});",
        )
        .unwrap();
        std::fs::write(
            ui.join("legacy.html"),
            "<script>window.onmessage = (e) => {}</script>",
        )
        .unwrap();
        std::fs::write(ui.join("notes.txt"), "addEventListener(\"message\"").unwrap();
        let warnings = super::ui_handshake_warnings(tmp.path());
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(warnings[0].starts_with("ui/js/old.js"));
        assert!(warnings[1].starts_with("ui/legacy.html"));
    }
}

#[cfg(test)]
mod tests {

    /// A diff of two large texts stays small: changes are lined up only
    /// while the table is a few MB, and what's shown is capped.
    #[test]
    fn test_a_contribution_diff_is_bounded() {
        let old: String = (0..30_000).map(|i| format!("a{i}\n")).collect();
        let new: String = (0..30_000).map(|i| format!("b{i}\n")).collect();
        let started = std::time::Instant::now();
        let out = super::line_diff(&old, &new);
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
        assert_eq!(out.len(), super::DIFF_LINES + 1);
        // a small change in a large text is still lined up exactly
        let edited = old.replacen("a15000\n", "a15000 changed\n", 1);
        assert_eq!(
            super::line_diff(&old, &edited),
            vec!["- a15000".to_string(), "+ a15000 changed".to_string()]
        );
    }
    use super::*;

    /// 0.5.84: before, an upgrade kept the key's FIRST scopes whatever it
    /// granted — a narrower grant didn't narrow and a wider one didn't widen.
    #[test]
    fn test_an_upgrade_gives_the_kept_key_exactly_what_was_granted() {
        let tmp = tempfile::tempdir().unwrap();
        let home = hearthloom_core::paths::Home::at(tmp.path());
        home.init().unwrap();
        let state = AppState {
            store: std::sync::Arc::new(
                hearthloom_core::store::Store::open(&home.db_path()).unwrap(),
            ),
            home,
            embedder: None,
            llm: None,
            auth_locked: Default::default(),
            bus: Default::default(),
            killswitch: Default::default(),
            running: Default::default(),
        };
        let package = |version: &str, scopes: &[&str]| {
            let dir = tmp.path().join(format!("pkg-{version}"));
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(
                dir.join("hearthember.json"),
                json!({"protocol": 1, "name": "scope-test", "version": version, "scopes": scopes})
                    .to_string(),
            )
            .unwrap();
            dir
        };
        let key_scopes = |id: &str| {
            state
                .store
                .list_api_keys()
                .unwrap()
                .into_iter()
                .find(|k| k.id == id)
                .map(|k| k.scopes)
                .unwrap()
        };
        let v = |xs: &[&str]| xs.iter().map(|s| s.to_string()).collect::<Vec<_>>();

        let (first, secret) =
            install_from_dir(&state, &package("1.0.0", &["read"]), Some(v(&["read"]))).unwrap();
        assert!(secret.is_some(), "a first install mints a key");
        assert_eq!(key_scopes(&first.api_key_id), v(&["read"]));

        let (wider, secret) = install_from_dir(
            &state,
            &package("1.1.0", &["read", "notify"]),
            Some(v(&["read", "notify"])),
        )
        .unwrap();
        assert!(secret.is_none(), "an upgrade keeps the key");
        assert_eq!(wider.api_key_id, first.api_key_id);
        assert_eq!(key_scopes(&first.api_key_id), v(&["read", "notify"]));

        install_from_dir(&state, &package("1.2.0", &["notify"]), Some(v(&["notify"]))).unwrap();
        assert_eq!(key_scopes(&first.api_key_id), v(&["notify"]));
    }

    #[test]
    fn test_version_satisfies() {
        assert!(version_satisfies("0.5.25", ">=0.5.25"));
        assert!(version_satisfies("0.5.26", ">=0.5.25"));
        assert!(!version_satisfies("0.5.24", ">=0.5.25"));
        assert!(version_satisfies("0.10.0", ">=0.9.0"));
        assert!(version_satisfies("1.0.0", ">0.9.9"));
        assert!(version_satisfies("0.5.25", "0.5.0")); // bare = >=
        assert!(!version_satisfies("0.5.25", "=0.5.24"));
    }

    #[test]
    fn test_manifest_validation() {
        let ok: Manifest = serde_json::from_value(json!({
            "protocol": 1, "name": "presence-sampler", "version": "0.1.0",
            "scopes": ["ingest"], "unknown_future_field": {"x": 1}
        }))
        .unwrap();
        ok.validate().unwrap();

        let bad_scope: Manifest = serde_json::from_value(json!({
            "protocol": 1, "name": "x", "version": "1", "scopes": ["admin"]
        }))
        .unwrap();
        assert!(bad_scope.validate().is_err());

        let bad_proto: Manifest = serde_json::from_value(json!({
            "protocol": 2, "name": "x", "version": "1"
        }))
        .unwrap();
        assert!(bad_proto.validate().is_err());

        for name in ["", "Self", "has space", "self", "-lead", &"a".repeat(41)] {
            let m: Manifest = serde_json::from_value(json!({
                "protocol": 1, "name": name, "version": "1"
            }))
            .unwrap();
            assert!(m.validate().is_err(), "{name:?} should be refused");
        }
    }

    #[test]
    fn test_an_upgrade_names_what_it_adds_and_what_needs_review() {
        let m = |v: Value| -> Manifest {
            serde_json::from_value(
                json!({"protocol": 1, "name": "x", "version": "1"})
                    .as_object()
                    .unwrap()
                    .clone()
                    .into_iter()
                    .chain(v.as_object().unwrap().clone())
                    .collect::<serde_json::Map<_, _>>()
                    .into(),
            )
            .unwrap()
        };
        let row = |manifest: Value, granted: &[&str]| hearthloom_core::store::PluginRow {
            name: "x".into(),
            version: "1".into(),
            manifest,
            granted_scopes: granted.iter().map(|s| s.to_string()).collect(),
            api_key_id: "ak".into(),
            sync: "local-only".into(),
            enabled: true,
            installed_at: String::new(),
            updated_at: String::new(),
        };
        // a first install compares with nothing
        assert_eq!(
            changes(None, &m(json!({"scopes": ["read"]}))),
            Changes::default()
        );
        // an ordinary upgrade: same reach, a new page; nothing to review
        let old = json!({"protocol": 1, "name": "x", "version": "1", "scopes": ["ingest"],
            "launch": {"darwin": "bin/x", "linux": "bin/x"}, "ui": {"card": [{"label": "a", "page": "a.html"}]}});
        let next = m(
            json!({"scopes": ["ingest"], "launch": {"darwin": "bin/x2", "linux": "bin/x2"},
            "ui": {"card": [{"label": "a", "page": "a.html"}], "desk": [{"label": "w", "page": "w.html"}]}}),
        );
        let c = changes(Some(&row(old.clone(), &["ingest"])), &next);
        assert!(c.upgrade && c.needs_review.is_empty(), "{c:?}");
        assert!(!c.new_program, "a changed program file is an upgrade");
        assert_eq!(c.pages_added, vec!["desk: w.html".to_string()]);
        // wider scopes are named (the grant rule withholds them)
        let c = changes(
            Some(&row(old, &["ingest"])),
            &m(json!({"scopes": ["ingest", "read"],
            "launch": {"darwin": "bin/x", "linux": "bin/x"}})),
        );
        assert_eq!(c.scopes_added, vec!["read".to_string()]);
        assert!(c.program_removed || !c.new_program);
        // a program where none ran, and new public files, need review
        let pure_ui = json!({"protocol": 1, "name": "x", "version": "1", "scopes": ["read"]});
        let c = changes(
            Some(&row(pure_ui, &["read"])),
            &m(json!({"scopes": ["read"],
            "launch": {"darwin": "bin/x", "linux": "bin/x"},
            "publish": [{"path": "/.well-known/x.txt", "file": "x.txt", "type": "text/plain"}]})),
        );
        assert!(c.new_program);
        assert_eq!(c.publish_added, vec!["/.well-known/x.txt".to_string()]);
        assert_eq!(c.needs_review.len(), 2, "{c:?}");
        // a program it carried but never ran here (placement cloud on this
        // node) starts once its placement lets it: that needs review too
        let cloud_only = json!({"protocol": 1, "name": "x", "version": "1", "scopes": ["read"],
            "placement": "cloud", "launch": {"darwin": "bin/x", "linux": "bin/x"}});
        let c = changes(
            Some(&row(cloud_only, &["read"])),
            &m(json!({"scopes": ["read"],
            "placement": "any", "launch": {"darwin": "bin/x", "linux": "bin/x"}})),
        );
        assert!(c.new_program && !c.needs_review.is_empty(), "{c:?}");
        // what it held can't be read: fail closed
        let c = changes(
            Some(&row(json!("garbage"), &["read"])),
            &m(json!({"scopes": ["read"]})),
        );
        assert!(!c.needs_review.is_empty());
    }

    #[test]
    fn test_route_table_default_deny() {
        let scopes = |s: &[&str]| s.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        // no scopes: only the self surface + bus
        assert!(plugin_route_allowed("/v1/plugins/self/kv/a", "PUT", &[]));
        assert!(plugin_route_allowed("/v1/bus/stream", "GET", &[]));
        assert!(!plugin_route_allowed("/v1/search", "GET", &[]));
        // ingest: exactly the write trio
        let ing = scopes(&["ingest"]);
        assert!(plugin_route_allowed("/v1/ingest", "POST", &ing));
        assert!(plugin_route_allowed("/v1/sources/virtual", "POST", &ing));
        assert!(plugin_route_allowed(
            "/v1/sources/virtual/x/promote",
            "POST",
            &ing
        ));
        assert!(plugin_route_allowed("/v1/ingest/movement", "POST", &ing));
        assert!(
            !plugin_route_allowed("/v1/ingest/location", "POST", &ing),
            "the person's location stays core's"
        );
        assert!(!plugin_route_allowed(
            "/v1/vehicles",
            "GET",
            &scopes(&["read"])
        ));
        assert!(!plugin_route_allowed(
            "/v1/trips/questions",
            "GET",
            &scopes(&["read"])
        ));
        assert!(!plugin_route_allowed("/v1/search", "GET", &ing));
        assert!(!plugin_route_allowed("/v1/notifications", "POST", &ing));
        // read: the record's read routes (EMBER_READABLE), nothing else
        let rd = scopes(&["read"]);
        assert!(plugin_route_allowed("/v1/search", "GET", &rd));
        assert!(plugin_route_allowed("/v1/stats", "GET", &rd));
        assert!(!plugin_route_allowed("/v1/export/start", "GET", &rd));
        assert!(!plugin_route_allowed("/v1/vault", "GET", &rd));
        assert!(!plugin_route_allowed("/v1/keys", "GET", &rd));
        assert!(
            !plugin_route_allowed("/v1/sources/virtual/gmail-live/search", "GET", &rd),
            "an ember never searches the mailbox"
        );
        assert!(!plugin_route_allowed("/v1/plugins", "GET", &rd));
        assert!(
            !plugin_route_allowed("/v1/query/stream", "GET", &rd),
            "Ask runs as the owner"
        );
        assert!(!plugin_route_allowed("/v1/search", "POST", &rd));
        assert!(!plugin_route_allowed("/v1/ingest", "POST", &rd));
    }

    #[test]
    fn test_publish_paths() {
        assert!(valid_publish_path(
            "/.well-known/appspecific/com.tesla.3p.public-key.pem"
        ));
        assert!(valid_publish_path("/.well-known/security.txt"));
        for bad in [
            "/.well-known/",
            "/.well-known/../x",
            "/.well-known/a//b",
            "/assets/x",
            "/.well-known/a b",
            "/.well-known/./x",
            "/.well-known/%2e%2e/x",
        ] {
            assert!(!valid_publish_path(bad), "{bad:?} should be refused");
        }
        let m = |publish: Value| -> Manifest {
            serde_json::from_value(
                json!({"protocol": 1, "name": "x", "version": "1", "publish": publish}),
            )
            .unwrap()
        };
        m(json!([{"path": "/.well-known/appspecific/k.pem", "file": "pub/k.pem"}]))
            .validate()
            .unwrap();
        assert!(
            m(json!([{"path": "/robots.txt", "file": "r"}]))
                .validate()
                .is_err(),
            "outside .well-known"
        );
        assert!(
            m(json!([{"path": "/.well-known/k", "file": "../key"}]))
                .validate()
                .is_err(),
            "file escapes data"
        );
        assert!(
            m(json!([
                {"path": "/.well-known/k", "file": "a"}, {"path": "/.well-known/k", "file": "b"}
            ]))
            .validate()
            .is_err(),
            "a path twice"
        );
    }

    /// A restored database can hold any manifest: the program an ember
    /// starts must be inside its own package (0.5.100).
    #[test]
    fn test_an_ember_starts_only_a_program_inside_its_package() {
        let tmp = tempfile::tempdir().unwrap();
        let home = hearthloom_core::paths::Home::at(tmp.path());
        home.init().unwrap();
        let state = AppState {
            store: std::sync::Arc::new(
                hearthloom_core::store::Store::open(&home.db_path()).unwrap(),
            ),
            home,
            embedder: None,
            llm: None,
            auth_locked: Default::default(),
            bus: Default::default(),
            killswitch: Default::default(),
            running: Default::default(),
        };
        let os_key = if cfg!(target_os = "macos") {
            "darwin"
        } else {
            std::env::consts::OS
        };
        for (name, entry) in [
            ("x", "/bin/sh"),
            ("x", "../../../bin/sh"),
            ("x", "bin/../../../sh"),
            ("x", "./bin/x"),
            ("../x", "bin/x"),
            ("a/b", "bin/x"),
        ] {
            let m: Manifest = serde_json::from_value(json!({
                "protocol": 1, "name": name, "version": "1", "launch": {os_key: entry}
            }))
            .unwrap();
            let err = sidecar_start(&state, &m).unwrap_err().to_string();
            assert!(
                err.contains("isn't a program inside its package"),
                "{name} {entry}: {err}"
            );
        }
        assert!(plain_relative(Path::new("bin/x")));
        assert!(!plain_relative(Path::new("")));
    }

    #[test]
    fn test_launch_entry_prefers_exact_target() {
        let os_key = if cfg!(target_os = "macos") {
            "darwin"
        } else {
            std::env::consts::OS
        };
        let m: Manifest = serde_json::from_value(json!({
            "protocol": 1, "name": "x", "version": "1",
            "launch": {os_key: "bin/generic", host_target(): "bin/exact"}
        }))
        .unwrap();
        assert_eq!(launch_entry(&m).map(String::as_str), Some("bin/exact"));
        let m: Manifest = serde_json::from_value(json!({
            "protocol": 1, "name": "x", "version": "1", "launch": {os_key: "bin/generic"}
        }))
        .unwrap();
        assert_eq!(launch_entry(&m).map(String::as_str), Some("bin/generic"));
        let m: Manifest = serde_json::from_value(json!({
            "protocol": 1, "name": "x", "version": "1", "launch": {"plan9": "bin/p"}
        }))
        .unwrap();
        assert!(
            launch_entry(&m).is_none(),
            "no binary for this platform = no sidecar"
        );
    }

    #[test]
    fn test_oauth_state_is_single_use_and_checked() {
        let name = format!("oauth-{}", uuid::Uuid::new_v4().simple());
        let st = "s3cr3t-state-0123456789";
        let url = format!("https://auth.example.com/authorize?client_id=c&state={st}");
        assert!(
            oauth_register(
                &name,
                st,
                "http://auth.example.com/a?state=s3cr3t-state-0123456789",
                900
            )
            .is_err(),
            "https only"
        );
        assert!(
            oauth_register(&name, st, "https://auth.example.com/a?state=other", 900).is_err(),
            "state must match"
        );
        assert!(
            oauth_register(&name, "short", "https://a.example.com/?state=short", 900).is_err(),
            "weak state"
        );
        oauth_register(&name, st, &url, 900).unwrap();
        assert_eq!(oauth_authorize_url(&name).as_deref(), Some(url.as_str()));
        assert!(
            !oauth_consume(&name, "s3cr3t-state-0123456780"),
            "wrong state"
        );
        assert!(oauth_consume(&name, st));
        assert!(!oauth_consume(&name, st), "single use");
        assert!(oauth_authorize_url(&name).is_none());
    }

    #[test]
    fn test_secrets_roundtrip_sealed_at_rest() {
        let tmp = tempfile::tempdir().unwrap();
        let home = hearthloom_core::paths::Home::at(tmp.path());
        home.init().unwrap();
        let state = AppState {
            store: std::sync::Arc::new(
                hearthloom_core::store::Store::open(&home.db_path()).unwrap(),
            ),
            home,
            embedder: None,
            llm: None,
            auth_locked: Default::default(),
            bus: Default::default(),
            killswitch: Default::default(),
            running: Default::default(),
        };
        secret_put(&state, "demo", "client_secret", b"ta-secret.0123456789").unwrap();
        let raw =
            std::fs::read(plugin_dir(&state, "demo").join("secrets/client_secret.sealed")).unwrap();
        assert!(
            !raw.windows(9).any(|w| w == b"ta-secret"),
            "no plaintext on disk"
        );
        assert_eq!(
            secret_get(&state, "demo", "client_secret")
                .unwrap()
                .unwrap(),
            b"ta-secret.0123456789"
        );
        assert!(secret_get(&state, "demo", "missing").unwrap().is_none());
        assert!(
            secret_get(&state, "other", "client_secret")
                .unwrap()
                .is_none(),
            "per-ember namespaces"
        );
        assert!(secret_put(&state, "demo", "../escape", b"x").is_err());
        assert!(secret_put(&state, "demo", ".hidden", b"x").is_err());
        assert!(secret_put(&state, "demo", "big", &vec![b'x'; SECRET_MAX_BYTES + 1]).is_err());
        let listed = secret_list(&state, "demo");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0]["key"], "client_secret");
        assert!(
            listed[0].get("value").is_none(),
            "listing never carries values"
        );
        assert!(secret_delete(&state, "demo", "client_secret"));
        assert!(secret_get(&state, "demo", "client_secret")
            .unwrap()
            .is_none());
    }

    #[test]
    fn test_safe_rel_path() {
        assert!(safe_rel_path("state/today.json").is_ok());
        assert!(safe_rel_path("../escape").is_err());
        assert!(safe_rel_path("a/../../b").is_err());
        assert!(safe_rel_path(".hidden").is_err());
        assert!(safe_rel_path("").is_err());
        assert_eq!(safe_rel_path("/leading/slash").unwrap(), "leading/slash");
    }
}
