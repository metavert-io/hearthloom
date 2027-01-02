//! The operator + capture layer (2026-07-21): auth, status, doctor,
//! keys, vault, export, sync, tasks/notes quick capture, ember dev
//! tools, notify, logs. Everything talks HTTP like the rest of the CLI;
//! the one local secret is the CLI's own PAT, kept in the macOS login
//! keychain (service `hearthloom-cli`, account = the node's base URL) —
//! a file fallback (~/.hearthloom/cli-key.<host>, 0600) covers linux.

use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};

use crate::client::Client;

const ACTOR: &str = "human:cli";
const KEYCHAIN_SERVICE: &str = "hearthloom-cli";

fn home() -> hearthloom_core::Home {
    hearthloom_core::Home::resolve().expect("resolving ~/.hearthloom")
}

/* ————— key storage ————— */

fn key_file_path(base_url: &str) -> std::path::PathBuf {
    let slug: String = base_url
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    home().root().join(format!("cli-key.{slug}"))
}

pub fn stored_key(base_url: &str) -> Option<String> {
    if cfg!(target_os = "macos") {
        let out = std::process::Command::new("/usr/bin/security")
            .args([
                "find-generic-password",
                "-s",
                KEYCHAIN_SERVICE,
                "-a",
                base_url,
                "-w",
            ])
            .output()
            .ok()?;
        if out.status.success() {
            let key = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !key.is_empty() {
                return Some(key);
            }
        }
        None
    } else {
        std::fs::read_to_string(key_file_path(base_url))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    }
}

fn store_key(base_url: &str, key: &str) -> Result<()> {
    if cfg!(target_os = "macos") {
        // -U updates in place on re-login
        hearthloom_core::secrets::keychain_add(
            &["-U", "-s", KEYCHAIN_SERVICE, "-a", base_url],
            key,
        )?;
        Ok(())
    } else {
        let path = key_file_path(base_url);
        hearthloom_core::secrets::write_private(&path, key.as_bytes())
    }
}

fn forget_key(base_url: &str) {
    if cfg!(target_os = "macos") {
        let _ = std::process::Command::new("/usr/bin/security")
            .args([
                "delete-generic-password",
                "-s",
                KEYCHAIN_SERVICE,
                "-a",
                base_url,
            ])
            .output();
    } else {
        let _ = std::fs::remove_file(key_file_path(base_url));
    }
}

/// Prompt without echo (POSIX stty; good enough for macOS + linux).
pub(crate) fn prompt_secret(label: &str) -> Result<String> {
    use std::io::Write;
    eprint!("{label}: ");
    std::io::stderr().flush().ok();
    let _ = std::process::Command::new("stty").arg("-echo").status();
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    let _ = std::process::Command::new("stty").arg("echo").status();
    eprintln!();
    Ok(line.trim().to_string())
}

pub(crate) fn prompt(label: &str) -> Result<String> {
    use std::io::Write;
    eprint!("{label}: ");
    std::io::stderr().flush().ok();
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    Ok(line.trim().to_string())
}

/* ————— auth ————— */

/// Sign in → mint a CLI-owned admin PAT → keychain. The session exists
/// only for the mint; the PAT (revocable in ☰ → API Keys as
/// `cli:<hostname>`) is what every later command sends.
pub async fn auth_login(base_url: &str, email: Option<String>) -> Result<()> {
    let email = match email {
        Some(e) => e,
        None => prompt("email")?,
    };
    let password = prompt_secret("password")?;
    let http = reqwest::Client::builder().build()?;
    let res = http
        .post(format!("{base_url}/v1/auth/login"))
        .json(&json!({"email": email, "password": password}))
        .send()
        .await
        .with_context(|| format!("couldn't reach {base_url}"))?;
    if !res.status().is_success() {
        let msg: Value = res.json().await.unwrap_or_default();
        bail!(
            "{}\n(if you open this node from its host's page, that page's password isn't this \
             node's. Make an admin key at {base_url}/#/settings/keys and run `auth login --key`)",
            msg.get("error")
                .and_then(|e| e.as_str())
                .unwrap_or("sign-in refused")
        );
    }
    let cookie = res
        .headers()
        .get_all(reqwest::header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find(|v| v.starts_with("hl_session="))
        .map(|v| v.split(';').next().unwrap_or_default().to_string())
        .ok_or_else(|| anyhow!("login succeeded but no session cookie came back"))?;
    let host = std::process::Command::new("hostname")
        .arg("-s")
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "shell".into());
    let minted: Value = http
        .post(format!("{base_url}/v1/keys"))
        .header(reqwest::header::COOKIE, &cookie)
        .json(&json!({
            "actor": ACTOR,
            "name": format!("cli:{host}"),
            "scopes": ["admin"],
        }))
        .send()
        .await?
        .json()
        .await?;
    let secret = minted
        .get("secret")
        .and_then(|s| s.as_str())
        .ok_or_else(|| anyhow!("key mint failed: {minted}"))?;
    if let Err(e) = store_key(base_url, secret) {
        // nobody holds it now: it shouldn't stay good
        let revoked = http
            .post(format!("{base_url}/v1/keys/self-revoke"))
            .bearer_auth(secret)
            .json(&json!({"actor": ACTOR}))
            .send()
            .await
            .is_ok_and(|res| res.status().is_success());
        if revoked {
            return Err(e.context("not signed in: the new key couldn't be kept, and was revoked"));
        }
        return Err(e.context(format!(
            "not signed in: the new key couldn't be kept. Revoke cli:{host} in ☰ → API Keys"
        )));
    }
    println!(
        "✓ signed in — a key named cli:{host} now lives in your {} (revoke it any time in ☰ → API Keys)",
        if cfg!(target_os = "macos") { "login keychain" } else { "~/.hearthloom/cli-key file" }
    );
    Ok(())
}

/// Keep a key the owner made on the node's own page, once the node has taken
/// it as an owner's. Typed or piped in, never an argument.
pub async fn auth_keep_key(base_url: &str) -> Result<()> {
    use std::io::{IsTerminal, Read};
    let key = if std::io::stdin().is_terminal() {
        prompt_secret(&format!("admin key from {base_url}/#/settings/keys"))?
    } else {
        let mut given = String::new();
        std::io::stdin().take(4096).read_to_string(&mut given)?;
        given.trim().to_string()
    };
    check_owner_key(base_url, &key).await?;
    store_key(base_url, &key)?;
    println!("✓ signed in — the key is kept for this node (revoke it any time in ☰ → API Keys)");
    Ok(())
}

/// Whether the node takes `key` as an owner's. No error quotes it.
async fn check_owner_key(base_url: &str, key: &str) -> Result<()> {
    if !key.starts_with("hl_") || key.contains(char::is_whitespace) {
        bail!("that isn't a key of Hearthloom's: it begins with hl_");
    }
    let res = reqwest::Client::builder()
        // the key goes to the address given, and no further
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(60))
        .build()?
        // only a key that may manage keys gets this list
        .get(format!("{base_url}/v1/keys"))
        .bearer_auth(key)
        .send()
        .await
        .with_context(|| format!("couldn't reach {base_url}"))?;
    match res.status().as_u16() {
        200..=299 => {
            let list: Value = res.json().await.unwrap_or_default();
            if !list["keys"].is_array() {
                bail!("{base_url} isn't a Hearthloom node: give the address the node itself has");
            }
            Ok(())
        }
        300..=399 => bail!("{base_url} leads on to another address: give that one, with https"),
        401 => bail!("the node doesn't know that key: copy it again, or make another"),
        403 => bail!("that key isn't an owner's: make one with `admin` ticked"),
        other => bail!("the node answered {other}"),
    }
}

pub async fn auth_status(client: &Client) -> Result<()> {
    let has_key = client.key().is_some();
    match client.get("/v1/stats", &[]).await {
        Ok(_) => println!(
            "✓ {} answers and accepts this shell's credentials ({})",
            client.base_url(),
            if has_key {
                "stored key"
            } else {
                "open posture — no key needed"
            },
        ),
        Err(e) => println!("✗ {}: {e}", client.base_url()),
    }
    Ok(())
}

pub async fn auth_logout(client: &Client) -> Result<()> {
    // best effort: revoke server-side, then forget locally either way
    let _ = client
        .post("/v1/keys/self-revoke", &json!({"actor": ACTOR}))
        .await;
    forget_key(client.base_url());
    println!("✓ key forgotten locally (and revoked on the node if it was reachable)");
    Ok(())
}

/* ————— status ————— */

pub async fn status(client: &Client, as_json: bool) -> Result<()> {
    let health = client.get("/health", &[]).await?;
    let stats = client.get("/v1/stats", &[]).await.ok();
    let vault = client.get("/v1/vault", &[]).await.ok();
    let imports = client.get("/v1/integrations/imports", &[]).await.ok();
    let peer = client.get("/v1/peer", &[]).await.ok();
    if as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "health": health, "stats": stats, "vault": vault,
                "imports": imports, "peer": peer,
            }))?
        );
        return Ok(());
    }
    let g = |v: &Option<Value>, path: &[&str]| -> Value {
        let mut cur = match v {
            Some(v) => v.clone(),
            None => return Value::Null,
        };
        for p in path {
            cur = cur.get(p).cloned().unwrap_or(Value::Null);
        }
        cur
    };
    println!(
        "hearthloom {} at {}",
        health
            .get("version")
            .and_then(|v| v.as_str())
            .unwrap_or("?"),
        client.base_url()
    );
    if let Some(s) = &stats {
        println!(
            "  record   {} episodes · {} entities · {} edges",
            g(&stats, &["episodes"]),
            s.get("entities").unwrap_or(&Value::Null),
            g(&stats, &["edges"])
        );
        let tend = [
            "review_pending",
            "quarantine_pending",
            "propositions_pending",
            "opportunities_pending",
        ]
        .iter()
        .map(|k| s.get(*k).and_then(|v| v.as_i64()).unwrap_or(0))
        .sum::<i64>();
        if tend > 0 {
            println!("  tend     {tend} waiting for you");
        }
    } else {
        println!("  record   (stats need auth — run `hearthloom auth login`)");
    }
    let locked = g(&vault, &["locked"]);
    if !locked.is_null() {
        println!(
            "  vault    {}",
            if locked == json!(true) {
                "locked"
            } else {
                "UNLOCKED"
            }
        );
    }
    if let Some(imp) = &imports {
        let delegated = imp
            .get("llm_delegated")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let here = imp
            .get("llm_here")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let blocked = imp
            .get("llm_blocked")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let pending: i64 = imp
            .get("interpreting")
            .and_then(|v| v.as_object())
            .map(|m| {
                m.values()
                    .filter_map(|e| e.get("pending").and_then(|p| p.as_i64()))
                    .sum()
            })
            .unwrap_or(0);
        let llm = if blocked {
            "PAUSED (provider needs attention)".to_string()
        } else if delegated {
            "delegated to the always-on peer".to_string()
        } else if here {
            "active on this node".to_string()
        } else {
            "no provider".to_string()
        };
        println!(
            "  thinking {llm}{}",
            if pending > 0 {
                format!(" · {pending} to interpret")
            } else {
                String::new()
            }
        );
    }
    if let Some(p) = &peer {
        if !p.get("url").map(Value::is_null).unwrap_or(true) {
            println!(
                "  peer     {} · last sync {}",
                g(&peer, &["url"]).as_str().unwrap_or("?"),
                g(&peer, &["last_outcome", "ts"])
                    .as_str()
                    .unwrap_or("never"),
            );
        }
    }
    Ok(())
}

/* ————— doctor ————— */

pub async fn doctor(client: &Client) -> Result<()> {
    let mut findings = 0usize;
    let mut warn = |msg: String| {
        findings += 1;
        println!("  ✗ {msg}");
    };
    println!("hearthloom doctor — encoding every wedge we've ever debugged:");

    // 1. how many daemons? (the orphan-daemon trap)
    let ps = std::process::Command::new("pgrep")
        .args(["-fl", "hearthloom daemon"])
        .output()?;
    let lines: Vec<String> = String::from_utf8_lossy(&ps.stdout)
        .lines()
        .map(String::from)
        .collect();
    match lines.len() {
        0 => println!("  · no daemon running (one auto-spawns on demand)"),
        1 => println!("  ✓ exactly one daemon: {}", lines[0]),
        n => warn(format!(
            "{n} daemons are fighting for the port — kill the target/ ones:\n      {}",
            lines.join("\n      ")
        )),
    }
    if lines.iter().any(|l| l.contains("/target/")) {
        warn("a daemon is running from a BUILD dir (target/…) — auto-spawned; the launchd one should win".into());
    }

    // 2. launchd points at the right binary (the deploy-binary trap)
    if cfg!(target_os = "macos") {
        let uid = std::process::Command::new("id").arg("-u").output()?;
        let uid = String::from_utf8_lossy(&uid.stdout).trim().to_string();
        let out = std::process::Command::new("launchctl")
            .args(["print", &format!("gui/{uid}/com.hearthloom.daemon")])
            .output()?;
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        if !out.status.success() {
            warn(
                "launchd agent com.hearthloom.daemon isn't loaded (scripts/install.sh installs it)"
                    .into(),
            );
        } else if let Some(line) = text
            .lines()
            .find(|l| l.trim_start().starts_with("program ="))
        {
            if line.contains(".local/bin/hearthloom") {
                println!("  ✓ launchd runs the installed CLI binary");
            } else {
                warn(format!(
                    "launchd runs {} — deploys to ~/.local/bin won't take",
                    line.trim()
                ));
            }
        }
    }

    // 3. the daemon answers, and versions agree
    match client.get("/health", &[]).await {
        Ok(h) => {
            let daemon_v = h.get("version").and_then(|v| v.as_str()).unwrap_or("?");
            let cli_v = env!("CARGO_PKG_VERSION");
            if daemon_v == cli_v {
                println!(
                    "  ✓ daemon answers at {} (v{daemon_v}, matches this CLI)",
                    client.base_url()
                );
            } else {
                warn(format!("daemon is v{daemon_v} but this CLI is v{cli_v} — kickstart the daemon after deploys"));
            }
        }
        Err(e) => warn(format!("no answer from {}: {e}", client.base_url())),
    }

    // 4. auth reaches past the door
    match client.get("/v1/stats", &[]).await {
        Ok(_) => println!("  ✓ credentials work (or the node is open-posture)"),
        Err(e) if e.to_string().contains("401") => warn(
            "the node requires sign-in and this shell has no key — run `hearthloom auth login`"
                .into(),
        ),
        Err(_) => {}
    }

    let home = home();
    // 5. embedding model (hybrid search)
    if home.models_dir().join("all-MiniLM-L6-v2.onnx").exists() {
        println!("  ✓ embedding model present (hybrid search on)");
    } else {
        println!("  · no embedding model — search is FTS-only (drop all-MiniLM-L6-v2.onnx + tokenizer.json in {})", home.models_dir().display());
    }

    // 6. WAL bloat (checkpoint starvation)
    if let Ok(meta) = std::fs::metadata(home.root().join("hearthloom.db-wal")) {
        let mb = meta.len() / 1_048_576;
        if mb > 512 {
            warn(format!("db WAL is {mb}MB — checkpoints are being starved; is something holding a read open?"));
        } else {
            println!("  ✓ db WAL healthy ({mb}MB)");
        }
    }

    // 7. PATH
    let on_path = std::env::var("PATH")
        .unwrap_or_default()
        .split(':')
        .any(|p| p.ends_with("/.local/bin") || p.ends_with("/.local/bin/"));
    if on_path {
        println!("  ✓ ~/.local/bin is on PATH");
    } else {
        warn("~/.local/bin is not on PATH — `hearthloom` won't be found from a fresh shell (rerun scripts/install.sh)".into());
    }

    if findings == 0 {
        println!("all clear.");
    } else {
        println!(
            "{findings} finding{}.",
            if findings == 1 { "" } else { "s" }
        );
    }
    Ok(())
}

/* ————— keys / vault / export / sync ————— */

pub async fn key_mint(client: &Client, name: &str, scopes: &[String]) -> Result<()> {
    let res = client
        .post(
            "/v1/keys",
            &json!({"actor": ACTOR, "name": name, "scopes": scopes}),
        )
        .await?;
    println!(
        "{}",
        res.get("secret").and_then(|s| s.as_str()).unwrap_or("?")
    );
    eprintln!("(shown once — store it now)");
    Ok(())
}

pub async fn key_list(client: &Client, as_json: bool) -> Result<()> {
    let res = client.get("/v1/keys", &[]).await?;
    if as_json {
        println!("{}", serde_json::to_string_pretty(&res)?);
        return Ok(());
    }
    for k in res
        .get("keys")
        .and_then(|v| v.as_array())
        .unwrap_or(&vec![])
    {
        println!(
            "{}  {}  [{}]{}  last used {}",
            k.get("id").and_then(|v| v.as_str()).unwrap_or("?"),
            k.get("name").and_then(|v| v.as_str()).unwrap_or("?"),
            k.get("scopes")
                .and_then(|v| v.as_array())
                .map(|a| a
                    .iter()
                    .filter_map(|s| s.as_str())
                    .collect::<Vec<_>>()
                    .join(","))
                .unwrap_or_default(),
            if k.get("revoked_at").map(|v| !v.is_null()).unwrap_or(false) {
                "  REVOKED"
            } else {
                ""
            },
            k.get("last_used_at")
                .and_then(|v| v.as_str())
                .unwrap_or("never"),
        );
    }
    Ok(())
}

pub async fn key_revoke(client: &Client, id: &str) -> Result<()> {
    client
        .post(&format!("/v1/keys/{id}/revoke"), &json!({"actor": ACTOR}))
        .await?;
    println!("✓ revoked {id}");
    Ok(())
}

pub async fn vault(client: &Client, action: Option<&str>, minutes: Option<u32>) -> Result<()> {
    match action {
        None | Some("status") => {
            let v = client.get("/v1/vault", &[]).await?;
            println!("{}", serde_json::to_string_pretty(&v)?);
        }
        Some(a @ ("unlock" | "lock")) => {
            let mut body = json!({"actor": ACTOR, "action": a});
            if let Some(m) = minutes {
                body["minutes"] = json!(m);
            }
            let v = client.post("/v1/vault", &body).await?;
            println!("{}", serde_json::to_string_pretty(&v)?);
        }
        Some(other) => bail!("vault takes status|unlock|lock, got {other:?}"),
    }
    Ok(())
}

pub async fn export(
    client: &Client,
    out: Option<std::path::PathBuf>,
    with_archives: bool,
) -> Result<()> {
    client
        .post(
            "/v1/export/start",
            &json!({"actor": ACTOR, "archives": with_archives}),
        )
        .await
        .map_err(|e| {
            if e.to_string().contains("vault") {
                anyhow!(
                    "{e}\n(an export contains everything — unlock first: hearthloom vault unlock)"
                )
            } else {
                e
            }
        })?;
    eprintln!("export started — waiting…");
    loop {
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        let s = client.get("/v1/export/status", &[]).await?;
        let phase = s.get("phase").and_then(|v| v.as_str()).unwrap_or("");
        if phase == "done" || s.get("ready").and_then(|v| v.as_bool()).unwrap_or(false) {
            break;
        }
        if phase == "failed" || s.get("error").map(|e| !e.is_null()).unwrap_or(false) {
            bail!("export failed: {s}");
        }
        eprint!(".");
    }
    eprintln!();
    let out = out.unwrap_or_else(|| {
        std::path::PathBuf::from(format!(
            "hearthloom-export-{}.zip",
            chrono::Utc::now().format("%Y%m%d-%H%M%S")
        ))
    });
    client.download("/v1/export/download", &out).await?;
    println!("✓ {}", out.display());
    Ok(())
}

/// `hearthloom node`: list the nodes, or change this one.
/// `hearthloom gmail connect <address>` — the Integrations card's connect,
/// from a terminal: the app password comes from stdin (prompted without
/// echo), never argv; the daemon tests the sign-in before keeping it.
pub async fn gmail_connect(client: &Client, address: &str) -> Result<()> {
    use std::io::{IsTerminal, Read};
    let password = if std::io::stdin().is_terminal() {
        prompt_secret("Gmail app password (myaccount.google.com/apppasswords)")?
    } else {
        let mut value = String::new();
        std::io::stdin().read_to_string(&mut value)?;
        value.trim().to_string()
    };
    if password.is_empty() {
        bail!("no app password — type it at the prompt, or pipe it in");
    }
    let out = client
        .post(
            "/v1/integrations/gmail",
            &json!({"actor": "human:cli", "user": address.trim(), "password": password}),
        )
        .await?;
    println!(
        "Gmail connected ({}) — watching for new mail; `hearthloom gmail` shows how it's going",
        address.trim()
    );
    if out["first"] == false && out["mailbox"]["embers"] == false {
        println!(
            "  embers don't see this mailbox until you say so: `hearthloom gmail set {} --embers on`",
            address.trim()
        );
    }
    Ok(())
}

/// `hearthloom gmail set <address> [--aliases a,b] [--embers on|off]`.
pub async fn gmail_set(
    client: &Client,
    address: &str,
    aliases: Option<Vec<String>>,
    embers: Option<bool>,
    as_json: bool,
) -> Result<()> {
    let mut body = json!({"actor": "human:cli", "address": address.trim()});
    if let Some(list) = aliases {
        body["aliases"] = json!(list);
    }
    if let Some(on) = embers {
        body["embers"] = json!(on);
    }
    let out = client.post("/v1/integrations/gmail", &body).await?;
    if as_json {
        println!("{}", serde_json::to_string_pretty(&out)?);
        return Ok(());
    }
    print_mailbox(&out["mailbox"]);
    Ok(())
}

/// One mailbox of `/v1/integrations/gmail`, as the CLI shows it.
fn print_mailbox(mb: &Value) {
    let s = |v: &Value| v.as_str().unwrap_or("").to_string();
    let watch = &mb["watch"];
    println!(
        "{}{} — live watch: {}",
        s(&mb["address"]),
        if mb["first"] == true { " (first)" } else { "" },
        s(&watch["state"])
    );
    println!(
        "  {} · catches up every {} min · embers {}",
        if watch["enabled"] == true {
            "on"
        } else {
            "off"
        },
        watch["every_minutes"].as_u64().unwrap_or(0),
        if mb["embers"] == true {
            "see it"
        } else {
            "don't see it"
        }
    );
    let aliases: Vec<String> = mb["aliases"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| a.as_str().map(String::from))
        .collect();
    if !aliases.is_empty() {
        println!("  also yours here: {}", aliases.join(", "));
    }
    if let Some(at) = watch["last_check"].as_str() {
        println!("  last checked {at}");
    }
    if let Some(at) = watch["last_new_mail"].as_str() {
        println!("  last new mail {at}");
    }
    if let Some(err) = watch["last_error"].as_str() {
        println!("  last error: {err}");
    }
    let others: Vec<String> = mb["also_watching"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|n| n.as_str().map(String::from))
        .collect();
    if !others.is_empty() {
        println!(
            "  also watched from: {} — one node per mailbox is enough; turn the others off",
            others.join(", ")
        );
    }
}

/// `hearthloom gmail status` / `hearthloom gmail watch on|off [--every N]`
/// — the live mail watch on the targeted node (CLI parity with the
/// Integrations card).
pub async fn gmail(
    client: &Client,
    address: Option<&str>,
    watch: Option<bool>,
    every: Option<u64>,
    as_json: bool,
) -> Result<()> {
    if watch.is_some() || every.is_some() {
        client
            .post(
                "/v1/integrations/gmail",
                &json!({"actor": "human:cli", "address": address, "watch": watch,
                        "every_minutes": every}),
            )
            .await?;
    }
    let status = client.get("/v1/integrations/gmail", &[]).await?;
    if as_json {
        println!("{}", serde_json::to_string_pretty(&status)?);
        return Ok(());
    }
    let s = |v: &Value| v.as_str().unwrap_or("").to_string();
    if status["configured"] != true {
        println!("Gmail isn't connected on this node (Integrations → Gmail in the dashboard)");
        return Ok(());
    }
    // a node from 0.5.98 on lists every mailbox
    if let Some(list) = status["mailboxes"].as_array().filter(|l| !l.is_empty()) {
        if list.len() > 1 {
            println!("{} mailboxes on this node:", list.len());
        }
        for mb in list {
            print_mailbox(mb);
        }
        return Ok(());
    }
    let watch = &status["watch"];
    println!(
        "Gmail {} — live watch: {}",
        s(&status["user"]),
        s(&watch["state"])
    );
    println!(
        "  {} · catches up every {} min",
        if watch["enabled"] == true {
            "on"
        } else {
            "off"
        },
        watch["every_minutes"].as_u64().unwrap_or(0)
    );
    if let Some(at) = watch["last_check"].as_str() {
        println!("  last checked {at}");
    }
    if let Some(at) = watch["last_new_mail"].as_str() {
        println!("  last new mail {at}");
    }
    if let Some(err) = watch["last_error"].as_str() {
        println!("  last error: {err}");
    }
    let others: Vec<String> = status["also_watching"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|n| n.as_str().map(String::from))
        .collect();
    if !others.is_empty() {
        println!(
            "  also watching a mailbox: {} — one node per mailbox is enough; turn the others off",
            others.join(", ")
        );
    }
    Ok(())
}

/// `hearthloom show <id>`: one memory's title and its whole text.
pub async fn show(client: &Client, id: &str, as_json: bool) -> Result<()> {
    let memory = client.get(&format!("/v1/episode/{id}"), &[]).await?;
    if as_json {
        println!("{memory}");
        return Ok(());
    }
    let s = |key: &str| memory[key].as_str().unwrap_or("");
    println!("{}\n", s("title"));
    println!("{}", s("body").trim_end());
    Ok(())
}

/// `hearthloom provenance <id>` — how a memory got here (v61): the
/// owner's detail view of it carries the provenance the dashboard shows.
pub async fn provenance(client: &Client, id: &str, as_json: bool) -> Result<()> {
    let memory = client.get(&format!("/v1/episode/{id}"), &[]).await?;
    let view = &memory["provenance"];
    if view.is_null() {
        bail!("no provenance shown for {id} — it is in the owner's view only (`hearthloom auth login`)");
    }
    if as_json {
        println!("{}", serde_json::to_string_pretty(view)?);
        return Ok(());
    }
    let s = |v: &Value| v.as_str().unwrap_or("").to_string();
    let node = |n: &Value| {
        let name = n["name"]
            .as_str()
            .or(n["id"].as_str())
            .unwrap_or("an unknown node");
        if n["this"] == true {
            format!("{name} (this node)")
        } else {
            name.to_string()
        }
    };
    let when = |v: &Value| {
        v.as_str()
            .map(|t| format!(" at {}", t[..t.len().min(16)].replace('T', " ")))
            .unwrap_or_default()
    };
    println!(
        "{} — {}/{} · trust {}",
        s(&memory["title"]),
        s(&memory["source"]),
        s(&memory["kind"]),
        s(&memory["trust"])
    );
    let on = if view["node"]["id"].is_null() {
        String::new()
    } else {
        format!(" on {}", node(&view["node"]))
    };
    if view["writer"].is_null() {
        println!("who first wrote it isn't known");
    } else {
        println!(
            "written by {}{on}{}",
            s(&view["writer_label"]),
            when(&view["at"])
        );
    }
    if let Some(by) = view["accepted_by_label"].as_str() {
        println!("let in by {by}");
    }
    let route = view["route"].as_array().cloned().unwrap_or_default();
    if route.len() > 1 {
        println!("route:");
        for hop in &route {
            println!("  → {}{}", node(&hop["node"]), when(&hop["at"]));
        }
    }
    if view["recorded"] == false {
        println!("(it arrived before Hearthloom kept track of where things came from)");
    }
    if let Some(task) = view["task"].as_object() {
        let t = |k: &str| task.get(k).cloned().unwrap_or(Value::Null);
        println!(
            "from a task by {}: {}",
            t("agent").as_str().unwrap_or("an agent"),
            s(&t("request"))
        );
        for read in t("read").as_array().into_iter().flatten() {
            println!("  read: {}", s(&read["what"]));
        }
        for wrote in t("wrote").as_array().into_iter().flatten() {
            println!("  wrote: {} {}", s(&wrote["kind"]), s(&wrote["id"]));
        }
    }
    if let Some(inputs) = view["summary_of"].as_array() {
        println!("summarises {} memories, e.g.:", inputs.len());
        for input in inputs.iter().take(5) {
            println!("  {} ({})", s(&input["title"]), s(&input["source"]));
        }
    }
    Ok(())
}

/// `hearthloom peer pair <address>` — what the wizard's "I already run
/// another node" does. The key comes from stdin (prompted without echo on
/// a terminal), never argv, where shell history and `ps` would keep it.
pub async fn peer_pair(client: &Client, address: &str, name: &str, as_json: bool) -> Result<()> {
    use std::io::{IsTerminal, Read};
    let address = address.trim().trim_end_matches('/');
    let key = if std::io::stdin().is_terminal() {
        prompt_secret("peer key (minted on that node: ☰ → API Keys, scope peer)")?
    } else {
        let mut value = String::new();
        std::io::stdin().read_to_string(&mut value)?;
        value.trim().to_string()
    };
    if key.is_empty() {
        bail!("no key — paste it at the prompt, or pipe it: printf '%s' \"$KEY\" | hearthloom peer pair {address}");
    }
    let res = client
        .post(
            "/v1/peer",
            &json!({"actor": "human:cli", "name": name, "url": address, "key": key}),
        )
        .await?;
    if as_json {
        println!("{}", serde_json::to_string_pretty(&res)?);
    } else {
        println!("paired with {name} ({address}) — syncing starts within minutes (`hearthloom sync --now` starts it now)");
    }
    Ok(())
}

/// `hearthloom peer unpair` — stop syncing; the node also retires its own
/// key on the other side when that node answers.
pub async fn peer_unpair(client: &Client, as_json: bool) -> Result<()> {
    let res = client
        .delete_json("/v1/peer", &json!({"actor": "human:cli"}))
        .await?;
    if as_json {
        println!("{}", serde_json::to_string_pretty(&res)?);
    } else if res["remote_key_revoked"] == true {
        println!("unpaired — and this node's key on the other one is revoked");
    } else {
        println!("unpaired — the other node didn't answer, so revoke this node's key on its API Keys page");
    }
    Ok(())
}

pub async fn node(
    client: &Client,
    name: Option<String>,
    thinking: Option<String>,
    imports: Option<String>,
    archives: Option<String>,
    as_json: bool,
) -> Result<()> {
    if name.is_some() || thinking.is_some() || imports.is_some() || archives.is_some() {
        client
            .post(
                "/v1/nodes",
                &json!({"name": name, "thinking": thinking, "imports": imports, "archives": archives}),
            )
            .await?;
    }
    let res = client.get("/v1/nodes", &[]).await?;
    if as_json {
        println!("{}", serde_json::to_string_pretty(&res)?);
        return Ok(());
    }
    let this = res.get("this").and_then(|v| v.as_str()).unwrap_or("");
    for n in res
        .get("nodes")
        .and_then(|v| v.as_array())
        .unwrap_or(&vec![])
    {
        let s = |k: &str| n.get(k).and_then(|v| v.as_str()).unwrap_or("?");
        let roles = n.get("roles").cloned().unwrap_or_default();
        let imports = if s("kind") == "cloud" {
            String::new()
        } else if roles.get("imports").and_then(|v| v.as_bool()) == Some(false) {
            " · doesn't import its files".into()
        } else {
            " · imports its files".into()
        };
        let imports = if roles.get("mail").and_then(|v| v.as_bool()) == Some(true) {
            format!("{imports} · watches Gmail")
        } else {
            imports
        };
        let imports = if roles.get("keeps_archives").and_then(|v| v.as_bool()) == Some(true) {
            format!("{imports} · keeps archives")
        } else if roles.get("always_on").and_then(|v| v.as_bool()) == Some(true) {
            format!("{imports} · always on")
        } else {
            imports
        };
        println!(
            "{}{}  v{} · {} · thinking {} · {} agent(s){} · seen {}",
            s("name"),
            if s("node_id") == this {
                " (this machine)"
            } else {
                ""
            },
            s("version"),
            s("kind"),
            roles
                .get("thinking")
                .and_then(|v| v.as_str())
                .unwrap_or("?"),
            roles.get("agents").and_then(|v| v.as_u64()).unwrap_or(0),
            imports,
            s("last_seen"),
        );
        // the mail archives it holds, which Ask on any node can search (0.5.88)
        for p in roles
            .get("pulling")
            .and_then(|v| v.as_array())
            .into_iter()
            .flatten()
        {
            let (done, total) = (
                p["done"].as_u64().unwrap_or(0),
                p["total"].as_u64().unwrap_or(1),
            );
            println!(
                "    bringing in {} — {:.1} of {:.1} GB",
                p["name"].as_str().unwrap_or("?"),
                done as f64 / 1e9,
                total as f64 / 1e9
            );
        }
        for a in roles
            .get("archives")
            .and_then(|v| v.as_array())
            .into_iter()
            .flatten()
        {
            if a["adapter"] == "gmail" {
                // every mailbox it searches (0.5.98), else the one older nodes name
                let accounts: Vec<&str> = match a["accounts"].as_array() {
                    Some(list) => list.iter().filter_map(|x| x.as_str()).collect(),
                    None => a["account"].as_str().into_iter().collect(),
                };
                println!(
                    "    gmail — the whole mailbox{}, searched live",
                    match accounts.as_slice() {
                        [] => String::new(),
                        [one] => format!(" of {one}"),
                        several => format!("es {}", several.join(", ")),
                    }
                );
                continue;
            }
            let messages = a["messages"]
                .as_u64()
                .map(|n| format!("{n} messages"))
                .unwrap_or_else(|| "counting".into());
            let span = match (a["first"].as_str(), a["last"].as_str()) {
                (Some(f), Some(l)) => format!(", {f} → {l}"),
                _ => String::new(),
            };
            let text = match a["text"].as_str() {
                Some("on") => "text searchable".to_string(),
                Some("off") => "headers only".to_string(),
                Some("starting") => "text being indexed".to_string(),
                Some(p) => format!("text {p} indexed"),
                None => "headers only".to_string(),
            };
            println!(
                "    archive {} — {messages}{span} · {text}",
                a["name"].as_str().unwrap_or("?")
            );
        }
    }
    Ok(())
}

pub async fn sync(client: &Client, now: bool, full: bool) -> Result<()> {
    if now {
        let res = client
            .post("/v1/peer/sync-now", &json!({"actor": ACTOR, "full": full}))
            .await?;
        println!("{}", serde_json::to_string_pretty(&res)?);
    } else {
        let res = client.get("/v1/peer", &[]).await?;
        println!("{}", serde_json::to_string_pretty(&res)?);
    }
    Ok(())
}

/* ————— host upgrade ————— */

pub async fn upgrade(client: &Client, check: bool) -> Result<()> {
    let info = client.get("/v1/version", &[]).await?;
    let current = info.get("current").and_then(|v| v.as_str()).unwrap_or("?");
    let latest = info.get("latest").and_then(|v| v.as_str());
    let update = info
        .get("update_available")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    match latest {
        Some(l) if update => println!("hearthloom {current} → {l} available"),
        Some(l) => {
            println!("✓ hearthloom {current} is the latest ({l})");
            return Ok(());
        }
        None => {
            println!("hearthloom {current} — the release channel isn't reachable right now");
            return Ok(());
        }
    }
    if let Some(n) = info.get("notes_url").and_then(|v| v.as_str()) {
        println!("  what's new: {n}");
    }
    if check {
        return Ok(());
    }
    if !info
        .get("can_self_update")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
    {
        bail!(
            "this node can't self-update (built from source, an unsupported platform, or a hosted \n               instance). Source builds: pull and rebuild. Hosted instances: your hosting provider updates the image."
        );
    }
    println!("downloading and verifying the official build…");
    let res = client.post("/v1/upgrade", &json!({})).await?;
    println!(
        "✓ upgrading to {} — the daemon is restarting; give it a few seconds",
        res.get("to").and_then(|v| v.as_str()).unwrap_or("?")
    );
    Ok(())
}

/* ————— capture ————— */

/// A node from before tasks had notes drops the one it is sent without a word.
fn knows_notes(answer: &Value) -> Result<()> {
    if answer.get("note").is_none() {
        bail!(
            "this Hearthloom is older than notes on tasks, so the note wasn't kept: update it \
             (hearthloom upgrade)"
        );
    }
    Ok(())
}

/// What a task says after a change: its line, and whether it has a note.
fn task_said(answer: &Value) -> String {
    let mut out = format!(
        "{}  {}",
        answer["id"].as_str().unwrap_or(""),
        answer["line"].as_str().unwrap_or("")
    );
    if answer["split"] == true {
        out.push_str("\n  The rest of what you wrote is in its note.");
    }
    if let Some(why) = note_state(&answer["note"]) {
        out.push_str(&format!("\n  {why}"));
    }
    out
}

/// Why a note isn't shown, when there is one.
fn note_state(note: &Value) -> Option<&'static str> {
    match note["state"].as_str()? {
        "vault" => Some("Its note is in your vault."),
        "missing" => Some("Its note isn't on this computer yet."),
        _ => None,
    }
}

pub async fn task_add(
    client: &Client,
    description: &str,
    note: Option<String>,
    as_json: bool,
) -> Result<()> {
    let res = client
        .post(
            "/v1/tasks",
            &json!({"actor": ACTOR, "description": description, "note": note}),
        )
        .await?;
    if as_json {
        println!("{}", serde_json::to_string_pretty(&res)?);
    } else if res["line"].is_string() {
        println!("✓ on the desk: {}", task_said(&res));
    } else {
        let id = res["id"].as_str().unwrap_or("");
        println!("✓ on the desk: {id}  {description}");
    }
    if note.is_some() {
        knows_notes(&res)?;
    }
    Ok(())
}

/// Change a task's line, its note, or both. `note`: Some(None) takes it off.
pub async fn task_edit(
    client: &Client,
    id: &str,
    line: Option<String>,
    note: Option<Option<String>>,
    as_json: bool,
) -> Result<()> {
    if line.is_none() && note.is_none() {
        bail!("say what to change: --line, --note, --note-file or --no-note");
    }
    let mut body = json!({"actor": ACTOR});
    if let Some(line) = line {
        body["description"] = json!(line);
    }
    if let Some(text) = note {
        // the version it has now: one changed meanwhile is never written over
        let now = client.get(&format!("/v1/tasks/{id}"), &[]).await?;
        knows_notes(&now)?;
        if let Some(why) = note_state(&now["note"]) {
            bail!("{why}");
        }
        let (version, id) = (&now["note"]["version"], &now["note"]["id"]);
        body["note"] = json!({"text": text, "version": version, "id": id});
    }
    let res = client.post(&format!("/v1/tasks/{id}"), &body).await?;
    if as_json {
        println!("{}", serde_json::to_string_pretty(&res)?);
    } else {
        println!("✓ {}", task_said(&res));
    }
    Ok(())
}

/// Work suggested for an agent. The node says the same whether or not there
/// is such an agent, and so does this.
pub async fn task_propose(client: &Client, work: &Value, as_json: bool) -> Result<()> {
    let made = client.post("/v1/tasks/proposals", work).await?;
    if as_json {
        println!("{}", serde_json::to_string_pretty(&made)?);
        return Ok(());
    }
    println!(
        "✓ suggested: {}  {}",
        made["id"].as_str().unwrap_or(""),
        made["line"].as_str().unwrap_or("")
    );
    println!("  Nothing runs until you start it in Hearthloom.");
    Ok(())
}

/// Where a handed-over task stands, in a few words.
fn handoff_words(h: &Value) -> String {
    let who = h["agent"].as_str().unwrap_or("Ask");
    match h["state"].as_str().unwrap_or("") {
        "choosing" => "AI is choosing the agent".into(),
        "needs_you" => format!("{who} needs you"),
        "queued" => format!("{who}: waiting to start"),
        "running" => format!("{who} is working on it"),
        "waiting" => format!("{who} hasn't picked it up"),
        "picked_up" => format!("{who} is working on it"),
        "done" => format!("{who} finished"),
        "check" => format!("{who} finished: check it"),
        "not_yet" => format!("{who} finished, you said no"),
        "unproven" => format!("{who} finished, but the file isn't there"),
        "not_done" => format!("{who} says it's not done"),
        "reopened" if h["agent"].is_null() => "reopened".into(),
        "reopened" => format!("reopened: {who} had finished"),
        "taken_back" => "taken back".into(),
        "failed" => format!("{who} couldn't finish"),
        "refused" => format!("{who} isn't allowed to"),
        "cancelled" => format!("{who}: stopped"),
        "answered" => "Ask replied instead of handing it on".into(),
        "no_agent" => "no agent fits this".into(),
        _ => "handed over".into(),
    }
}

/// The list as the Desk parts it: `mine`, `with_agents`, `other_work` (asked
/// of agents, not a to-do), `agents_own` (what agents are settling),
/// `agents_own_tasks` (tasks they made; `_finished` a line per agent since you
/// last looked, `_ended` each one), `suggested` (work for an agent that waits
/// for your answer), `finished`. Each to-do carries its
/// `handoff`.
async fn task_parts(client: &Client) -> Result<Value> {
    let tasks = client
        .get(
            "/v1/tasks",
            &[("status", "open".to_string()), ("limit", "500".to_string())],
        )
        .await?;
    let given = client.get("/v1/tasks/handoffs", &[]).await?;
    // an older node doesn't know these
    let waiting = client.get("/v1/tasks/proposals", &[]).await;
    let (mut mine, mut with) = (vec![], vec![]);
    for mut task in tasks["tasks"].as_array().cloned().unwrap_or_default() {
        let stands = given["tasks"][task["id"].as_str().unwrap_or("")].clone();
        let agents = stands["side"] == "agent";
        task["handoff"] = stands;
        if agents { &mut with } else { &mut mine }.push(task);
    }
    Ok(json!({
        "mine": mine, "with_agents": with, "other_work": given["other"],
        "agents_own": given["own"], "agents_own_tasks": given["own_tasks"],
        "agents_own_finished": given["own_finished"], "agents_own_ended": given["own_ended"],
        "suggested": waiting.unwrap_or_default()["proposals"], "finished": given["finished"],
        "agents": given["agents"], "ask": given["ask"], "last": given["last"],
    }))
}

/// What one agent finished of agents' own tasks since you last looked.
fn finished_line(line: &Value) -> String {
    let count = |k: &str| line[k].as_i64().unwrap_or(0);
    let mut said = Vec::new();
    if count("done") > 0 {
        said.push(format!("finished {}", count("done")));
    }
    if count("not_done") > 0 {
        said.push(format!("couldn't finish {}", count("not_done")));
    }
    format!(
        "{} {}",
        line["agent"].as_str().unwrap_or("an agent"),
        said.join(", ")
    )
}

/// A task an agent made: whose, for whom, how it stands, and what it is.
fn own_line(task: &Value) -> String {
    let by = task["by"].as_str().unwrap_or("an agent");
    let whom = match task["kind"].as_str() {
        Some("note") => format!("{by}, for itself"),
        Some("proposal") => format!("{by}, for you"),
        Some("job") => {
            let who = task["agent"].as_str().filter(|a| !a.is_empty());
            let by = task["from"].as_str().unwrap_or(by);
            format!("{by}, for {}", who.unwrap_or("an agent you choose"))
        }
        _ => format!("{by}, for {}", task["for"].as_str().unwrap_or("an agent")),
    };
    let stands = match task["state"].as_str().unwrap_or("") {
        "to_do" => "not started".into(),
        "" if task["kind"] == "job" => {
            "start it in Hearthloom, take it back to do it yourself, or dismiss it".into()
        }
        "proposed" => "take it back to make it yours, or dismiss it".into(),
        "stopped" => "stopped".into(),
        "taken" => "you took it".into(),
        "done" if task["kind"] == "proposal" => "ended".into(),
        "done" => "says it's done".into(),
        "not_done" => "says it's not done".into(),
        state => handoff_words(
            &json!({"state": state, "agent": match task["kind"].as_str() {
                Some("asked") => &task["for"],
                _ => &task["by"],
            }}),
        ),
    };
    format!(
        "{}  {}  ({whom})  [{stands}]",
        task["id"].as_str().unwrap_or(""),
        hearthloom_core::one_line(task["what"].as_str().unwrap_or(""))
    )
}

fn task_line(task: &Value) -> String {
    let stands = match &task["handoff"] {
        Value::Null => String::new(),
        h if h["state"] == "taken_back" => String::new(),
        h => format!("  [{}]", handoff_words(h)),
    };
    let line = match task["line"].as_str() {
        Some(line) => line.to_string(),
        None => hearthloom_core::store::task_line(task["description"].as_str().unwrap_or("")),
    };
    // (`note` of a task in `finished` is a word of its hand-over)
    let note = match task["note"].is_object() {
        true => "  (has a note)",
        false => "",
    };
    format!(
        "{}  {line}{note}{stands}",
        task["id"].as_str().unwrap_or("")
    )
}

pub async fn task_list(client: &Client, only: Option<&str>, as_json: bool) -> Result<()> {
    let parts = task_parts(client).await?;
    if as_json {
        let shown = match only {
            None => parts,
            Some("with_agents") => {
                json!({"with_agents": parts["with_agents"], "other_work": parts["other_work"]})
            }
            Some("agents_own") => json!({
                "agents_own": parts["agents_own"],
                "agents_own_tasks": parts["agents_own_tasks"],
                "agents_own_finished": parts["agents_own_finished"],
            }),
            Some(part) => json!({part: parts[part]}),
        };
        println!("{}", serde_json::to_string_pretty(&shown)?);
        return Ok(());
    }
    let rows = |part: &str| parts[part].as_array().cloned().unwrap_or_default();
    let heading = |name: &str, n: usize| {
        if only.is_none() {
            println!("{name} ({n})");
        }
    };
    if only.is_none_or(|o| o == "mine") {
        let list = rows("mine");
        heading("Mine", list.len());
        list.iter().for_each(|t| println!("  {}", task_line(t)));
    }
    if only.is_none_or(|o| o == "with_agents") {
        let (list, other) = (rows("with_agents"), rows("other_work"));
        heading("With agents", list.len() + other.len());
        list.iter().for_each(|t| println!("  {}", task_line(t)));
        for work in &other {
            println!(
                "  (not a task)  {}  [{}]",
                work["what"].as_str().unwrap_or(""),
                handoff_words(work)
            );
        }
    }
    if only.is_none_or(|o| o == "agents_own") {
        let (list, made) = (rows("agents_own"), rows("agents_own_tasks"));
        heading("Agents' own", list.len() + made.len());
        made.iter().for_each(|t| println!("  {}", own_line(t)));
        for talk in &list {
            println!(
                "  {} and {}: {}  ({} messages)",
                talk["between"][0].as_str().unwrap_or(""),
                talk["between"][1].as_str().unwrap_or(""),
                talk["about"].as_str().unwrap_or("(locked)"),
                talk["messages"]
            );
        }
        for line in &rows("agents_own_finished") {
            println!("  {}", finished_line(line));
        }
    }
    let waiting = rows("suggested");
    if only.is_none() && !waiting.is_empty() {
        heading("Suggested for your agents", waiting.len());
        waiting.iter().for_each(|t| println!("  {}", own_line(t)));
    }
    Ok(())
}

pub async fn task_show(client: &Client, id: &str, as_json: bool) -> Result<()> {
    let parts = task_parts(client).await?;
    let find = |names: &[&str]| {
        let rows = names.iter().filter_map(|part| parts[*part].as_array());
        rows.flatten().find(|t| t["id"] == id).cloned()
    };
    let made = match find(&["suggested"]) {
        // the list has its line only
        Some(_) => Some(
            client
                .get(&format!("/v1/tasks/proposals/{id}"), &[])
                .await?,
        ),
        None => find(&["agents_own_tasks", "agents_own_ended"]),
    };
    if let Some(task) = &made {
        if as_json {
            println!("{}", serde_json::to_string_pretty(task)?);
            return Ok(());
        }
        println!("{}", own_line(task));
        for (name, field) in [("", "details"), ("done when: ", "done_when"), ("", "note")] {
            if let Some(text) = task[field].as_str().filter(|t| !t.is_empty()) {
                println!("{name}{text}");
            }
        }
        return Ok(());
    }
    let listed = ["mine", "with_agents", "finished"]
        .iter()
        .filter_map(|part| parts[*part].as_array())
        .flatten()
        .find(|t| t["id"] == id);
    // the task itself: its note, and one that no list shows (put away, later)
    let one = client.get(&format!("/v1/tasks/{id}"), &[]).await;
    let task = match (listed.cloned(), one) {
        (None, Err(err)) => return Err(err),
        (Some(task), Err(_)) => task,
        (listed, Ok(one)) => {
            let mut task = one["task"].clone();
            for (field, value) in listed.iter().filter_map(|t| t.as_object()).flatten() {
                task[field] = value.clone();
            }
            for field in ["line", "rest", "note"] {
                task[field] = one[field].clone();
            }
            task
        }
    };
    if as_json {
        println!("{}", serde_json::to_string_pretty(&task)?);
        return Ok(());
    }
    println!("{}", task_line(&task));
    for text in [&task["rest"], &task["note"]["text"]] {
        if let Some(text) = text.as_str().filter(|t| !t.is_empty()) {
            println!("\n{text}\n");
        }
    }
    if let Some(why) = note_state(&task["note"]) {
        println!("{why}");
    }
    if let Some(how) = task["how"].as_str() {
        let who = task["agent"].as_str().unwrap_or("an agent");
        println!(
            "finished: {}",
            match how {
                "said" => format!("{who} says it's done"),
                "checked" => format!("{who}, checked"),
                _ => format!("{who}, you confirmed it"),
            }
        );
    }
    if let Some(result) = task["result"].as_str().filter(|r| !r.is_empty()) {
        println!("{result}");
    }
    let handoff = &task["handoff"];
    if handoff["state"] == "taken_back" {
        return Ok(());
    }
    if let Some(when) = handoff["done"]["when"].as_str().filter(|w| !w.is_empty()) {
        println!("done when: {when}");
    }
    if let Some(note) = handoff["note"].as_str().filter(|n| !n.is_empty()) {
        println!("{note}");
    }
    for step in handoff["steps"].as_array().into_iter().flatten() {
        println!(
            "  {} and {}: {} messages",
            step["between"][0].as_str().unwrap_or(""),
            step["between"][1].as_str().unwrap_or(""),
            step["messages"]
        );
    }
    Ok(())
}

/// Tick off, reopen or take back: one POST, and what it means in words.
pub async fn task_move(
    client: &Client,
    id: &str,
    route: &str,
    words: &str,
    as_json: bool,
) -> Result<()> {
    let res = client
        .post(&format!("/v1/tasks/{id}/{route}"), &json!({"actor": ACTOR}))
        .await?;
    if as_json {
        println!("{}", serde_json::to_string_pretty(&res)?);
    } else {
        println!("✓ {words}");
    }
    Ok(())
}

pub async fn task_give(
    client: &Client,
    id: &str,
    to: Option<String>,
    say: Option<String>,
    with_note: bool,
    (done_when, decides): (&str, &str),
    as_json: bool,
) -> Result<()> {
    let to = match to {
        Some(to) => to,
        None => client.get("/v1/tasks/handoffs", &[]).await?["last"]
            .as_str()
            .map(String::from)
            .ok_or_else(|| anyhow::anyhow!("say who: --to <agent> or --ask"))?,
    };
    // without words of its own it is given the task's, by the node
    let mut body = json!({"to": to, "done_when": done_when, "decides": decides});
    if let Some(words) = say {
        body["request"] = json!(words);
    }
    if !with_note {
        body["note"] = json!(false);
    }
    let res = client.post(&format!("/v1/tasks/{id}/give"), &body).await?;
    if as_json {
        println!("{}", serde_json::to_string_pretty(&res)?);
        return Ok(());
    }
    let given = client.get("/v1/tasks/handoffs", &[]).await?;
    println!("✓ {}", handoff_words(&given["tasks"][id]));
    if let Some(said) = note_words(&res) {
        println!("  {said}");
    }
    Ok(())
}

/// What became of the task's note as it was given; nothing where it has none,
/// or it was left out as asked.
fn note_words(answer: &Value) -> Option<String> {
    if answer["note_sent"] == true {
        return Some("Its note was sent too.".into());
    }
    answer["note_left"].as_str().map(String::from)
}

pub async fn note_new(client: &Client, title: Option<String>) -> Result<()> {
    let title = match title {
        Some(t) => t,
        None => prompt("title")?,
    };
    // $EDITOR flow: seed a temp file, edit, read back
    let tmp = std::env::temp_dir().join(format!("hearthloom-note-{}.md", std::process::id()));
    std::fs::write(&tmp, "")?;
    let editor = std::env::var("EDITOR").unwrap_or_else(|_| "vi".into());
    let status = std::process::Command::new(&editor)
        .arg(&tmp)
        .status()
        .with_context(|| format!("launching {editor}"))?;
    if !status.success() {
        bail!("{editor} exited nonzero — note not saved");
    }
    let body = std::fs::read_to_string(&tmp).unwrap_or_default();
    let _ = std::fs::remove_file(&tmp);
    if body.trim().is_empty() {
        bail!("empty note — nothing saved");
    }
    client
        .post(
            "/v1/notes",
            &json!({"actor": ACTOR, "title": title, "body": body}),
        )
        .await?;
    println!("✓ note saved: {title}");
    Ok(())
}

pub async fn note_list(client: &Client) -> Result<()> {
    let res = client.get("/v1/notes", &[("limit", "15".into())]).await?;
    for n in res
        .get("notes")
        .and_then(|v| v.as_array())
        .unwrap_or(&vec![])
    {
        println!(
            "{}  {}",
            n.get("modified_at")
                .or(n.get("updated_at"))
                .and_then(|v| v.as_str())
                .map(|s| &s[..10.min(s.len())])
                .unwrap_or("          "),
            n.get("title")
                .and_then(|v| v.as_str())
                .unwrap_or("(untitled)"),
        );
    }
    Ok(())
}

/* ————— embers (dev tools — NOT an installer) ————— */

pub fn ember_validate(dir: &std::path::Path) -> Result<()> {
    let manifest = hearthloom_daemon::plugins::load_manifest(dir)?;
    println!("✓ valid ember: {} v{}", manifest.name, manifest.version);
    println!("  scopes: {}", manifest.scopes.join(", "));
    if let Some(rel) = manifest.launch.get("darwin") {
        if dir.join(rel).exists() {
            println!("  ✓ launch.darwin → {rel}");
        } else {
            bail!("launch.darwin points at {rel:?}, which isn't in the package");
        }
    }
    if let Some(ui) = &manifest.ui {
        for (section, entries) in [
            (
                "nav",
                ui.get("nav").map(|v| vec![v.clone()]).unwrap_or_default(),
            ),
            (
                "visualize",
                ui.get("visualize")
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default(),
            ),
            (
                "hamburger",
                ui.get("hamburger")
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default(),
            ),
            (
                "desk",
                ui.get("desk")
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default(),
            ),
        ] {
            for e in entries {
                if let Some(page) = e.get("page").and_then(|p| p.as_str()) {
                    if dir.join("ui").join(page).exists() {
                        println!("  ✓ ui.{section} → {page}");
                    } else {
                        bail!("ui.{section} points at {page:?}, which isn't in ui/");
                    }
                }
            }
        }
    }
    for warning in hearthloom_daemon::plugins::ui_handshake_warnings(dir) {
        println!("  ⚠ {warning}");
    }
    Ok(())
}

pub fn ember_pack(dir: &std::path::Path, out: Option<std::path::PathBuf>) -> Result<()> {
    ember_validate(dir)?;
    let manifest = hearthloom_daemon::plugins::load_manifest(dir)?;
    let out = out.unwrap_or_else(|| {
        std::path::PathBuf::from(format!("{}-{}.zip", manifest.name, manifest.version))
    });
    // a bare file name has an empty parent, which canonicalize refuses
    let parent = out
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(std::path::Path::new("."));
    let out_abs = std::fs::canonicalize(parent)?.join(out.file_name().unwrap_or_default());
    // the same packer `ember install <folder>` uses: dotfiles left out,
    // file modes kept, no `zip` tool needed (and not last run's zip)
    let _ = std::fs::remove_file(&out_abs);
    let bytes = hearthloom_daemon::plugins::pack_dir(dir)?;
    std::fs::write(&out_abs, bytes).with_context(|| format!("writing {}", out_abs.display()))?;
    println!("✓ {}", out_abs.display());
    Ok(())
}

pub async fn ember_list(client: &Client, as_json: bool) -> Result<()> {
    let res = client.get("/v1/plugins", &[]).await?;
    if as_json {
        println!("{res}");
        return Ok(());
    }
    let list = res
        .get("plugins")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    if list.is_empty() {
        println!("no embers installed (☰ → Integrations → embers)");
    }
    for p in list {
        println!(
            "{} v{}  {}{}",
            p.get("name").and_then(|v| v.as_str()).unwrap_or("?"),
            p.get("version").and_then(|v| v.as_str()).unwrap_or("?"),
            if p.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false) {
                if p.get("running").and_then(|v| v.as_bool()).unwrap_or(false) {
                    "running"
                } else {
                    "enabled"
                }
            } else {
                "disabled"
            },
            p.get("sync")
                .and_then(|v| v.as_str())
                .map(|s| if s == "mirror" { " · mirrored" } else { "" })
                .unwrap_or(""),
        );
    }
    Ok(())
}

pub fn ember_logs(name: &str, follow: bool) -> Result<()> {
    let path = home().root().join("plugins").join(name).join("plugin.log");
    if !path.exists() {
        bail!("no log at {} — is the ember installed?", path.display());
    }
    tail_file(&path, follow)
}

/* ————— notify / logs ————— */

pub async fn notify(client: &Client, title: &str, body: Option<String>) -> Result<()> {
    // origin derives from the KEY server-side; the body field is required
    client
        .post(
            "/v1/notifications",
            &json!({
                "title": title,
                "body": body.unwrap_or_default(),
            }),
        )
        .await?;
    println!("✓ the bell will ring");
    Ok(())
}

pub fn logs(follow: bool) -> Result<()> {
    let path = home().root().join("daemon.log");
    tail_file(&path, follow)
}

fn tail_file(path: &std::path::Path, follow: bool) -> Result<()> {
    let strip = |line: &str| -> String {
        // drop ANSI color noise for shell readability
        let mut out = String::with_capacity(line.len());
        let mut chars = line.chars();
        while let Some(c) = chars.next() {
            if c == '\u{1b}' {
                for d in chars.by_ref() {
                    if d.is_ascii_alphabetic() {
                        break;
                    }
                }
            } else {
                out.push(c);
            }
        }
        out
    };
    let content = std::fs::read_to_string(path).unwrap_or_default();
    for line in content
        .lines()
        .rev()
        .take(40)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
    {
        println!("{}", strip(line));
    }
    if follow {
        let mut pos = content.len() as u64;
        loop {
            std::thread::sleep(std::time::Duration::from_millis(500));
            let meta = std::fs::metadata(path)?;
            if meta.len() > pos {
                use std::io::{Read, Seek};
                let mut f = std::fs::File::open(path)?;
                f.seek(std::io::SeekFrom::Start(pos))?;
                let mut buf = String::new();
                f.read_to_string(&mut buf)?;
                pos = meta.len();
                for line in buf.lines() {
                    println!("{}", strip(line));
                }
            } else if meta.len() < pos {
                pos = 0; // rotated
            }
        }
    }
    Ok(())
}

/* ————— operator secrets (.env.sealed) ————— */

/// `hearthloom secret set KEY` — value from stdin, persisted through
/// core secrets::set_env_vars (re-seals; a naive .env write would
/// clobber the sealed file). Restart the daemon to apply.
pub fn secret_set(home: &hearthloom_core::Home, key: &str) -> Result<()> {
    let key = key.trim();
    if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        bail!("secret names are [A-Za-z0-9_]");
    }
    use std::io::Read;
    let mut value = String::new();
    std::io::stdin().read_to_string(&mut value)?;
    let value = value.trim();
    if value.is_empty() {
        bail!(
            "empty value on stdin — pipe it: printf '%s' \"$VALUE\" | hearthloom secret set {key}"
        );
    }
    hearthloom_core::secrets::set_env_vars(home.root(), &[(key, value)])?;
    let sealed = home.root().join(".env.sealed").exists();
    println!(
        "{key} saved to {}. Restart the daemon to apply:",
        if sealed {
            ".env.sealed (encrypted)"
        } else {
            ".env (plaintext - no master key)"
        }
    );
    println!("  launchctl kickstart -k gui/$(id -u)/com.hearthloom.daemon");
    Ok(())
}

/// `hearthloom secret list` — names only, never values.
pub fn secret_list(home: &hearthloom_core::Home) -> Result<()> {
    let Some(content) = hearthloom_core::secrets::load_sealed_env(home.root()) else {
        println!("no secrets configured (no .env / .env.sealed)");
        return Ok(());
    };
    let mut names: Vec<&str> = content
        .lines()
        .filter_map(|l| {
            let l = l.trim();
            if l.is_empty() || l.starts_with('#') {
                return None;
            }
            l.split('=').next().map(str::trim)
        })
        .collect();
    names.sort_unstable();
    names.dedup();
    for n in names {
        println!("{n}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whether a task's note went along is always said, unless it has none.
    #[test]
    fn test_giving_a_task_says_what_became_of_its_note() {
        let said = |answer: Value| note_words(&answer);
        assert_eq!(
            said(json!({"note_sent": true})).as_deref(),
            Some("Its note was sent too.")
        );
        let why = "Its note is in your vault, so it wasn't sent.";
        assert_eq!(
            said(json!({"note_sent": false, "note_left": why})).as_deref(),
            Some(why)
        );
        assert_eq!(said(json!({"note_sent": false})), None);
        assert_eq!(said(json!({"waiting": true})), None, "an older node");
    }

    /// Something that answers one request with `status` and `body`.
    async fn answers(status: &'static str, body: &'static str) -> String {
        let listens = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = format!("http://{}", listens.local_addr().unwrap());
        tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let (mut s, _) = listens.accept().await.unwrap();
            let _ = s.read(&mut [0; 2048]).await;
            let size = body.len();
            let answer = format!("HTTP/1.1 {status}\r\ncontent-length: {size}\r\n\r\n{body}");
            let _ = s.write_all(answer.as_bytes()).await;
        });
        at
    }

    /// Only a key the node takes as its owner's is kept, and no refusal
    /// shows it.
    #[tokio::test]
    async fn test_a_key_is_kept_only_when_it_is_the_owners() {
        let key = "hl_made-up-for-this-test";
        let node = answers("200 OK", r#"{"keys": []}"#).await;
        check_owner_key(&node, key).await.unwrap();
        for (status, body, says) in [
            ("401 Unauthorized", "{}", "doesn't know that key"),
            ("403 Forbidden", "{}", "isn't an owner's"),
            ("500 Internal Server Error", "{}", "answered 500"),
            // a web site says 200 to anything
            ("200 OK", "<html></html>", "isn't a Hearthloom node"),
            ("200 OK", r#"{"status": "ok"}"#, "isn't a Hearthloom node"),
            (
                "301 Moved Permanently\r\nlocation: https://brain.example.com/v1/keys",
                "",
                "leads on to another address",
            ),
        ] {
            let node = answers(status, body).await;
            let refused = check_owner_key(&node, key).await.unwrap_err();
            assert!(refused.to_string().contains(says), "{refused}");
            assert!(!format!("{refused:#}").contains(key));
        }
        // a password pasted by mistake goes nowhere
        let refused = check_owner_key("http://127.0.0.1:1", "my password").await;
        assert!(refused.unwrap_err().to_string().contains("begins with hl_"));
    }
}
