//! HTTP client for the daemon — the CLI never opens the database itself
//! (design law #4). If no daemon is running, one is spawned in the
//! background by re-execing this binary with `daemon run`.

use std::process::{Command, Stdio};
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use hearthloom_core::config::Config;
use hearthloom_core::Home;
use serde_json::Value;

/// What is at the daemon's address.
#[derive(Debug, PartialEq)]
enum Found {
    Up,
    /// Something is, but it doesn't answer yet.
    Slow,
    Nothing,
}

pub struct Client {
    base_url: String,
    /// true = user pointed --url at another node; never auto-spawn
    remote: bool,
    key: Option<String>,
    http: reqwest::Client,
    home: Home,
}

/// Which key goes along. The shell's own goes to whatever node is asked; the
/// one in this install's .env opens the node here, and is sent nowhere else.
fn key_for(
    shell: Option<String>,
    install: Option<String>,
    here: bool,
    stored: impl FnOnce() -> Option<String>,
) -> Option<String> {
    shell.or(install.filter(|_| here)).or_else(stored)
}

/// What the shell itself says: asked once, before a .env is read into the
/// environment.
fn shell_key() -> Option<String> {
    static KEY: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    KEY.get_or_init(key_in_env).clone()
}

fn key_in_env() -> Option<String> {
    let key = std::env::var("HEARTHLOOM_API_KEY").ok()?;
    Some(key.trim().to_string()).filter(|k| !k.is_empty())
}

/// Is this address on this computer?
fn is_here(base_url: &str, host: &str) -> bool {
    let at = reqwest::Url::parse(base_url).ok();
    let at = at.as_ref().and_then(|u| u.host_str()).unwrap_or_default();
    matches!(at, "127.0.0.1" | "localhost" | "[::1]") || at == host
}

impl Client {
    pub fn new(home: Home) -> Result<Self> {
        Self::with_url(home, None)
    }

    /// `--url` targets any node (the tenant included); a remote target
    /// is never auto-spawned. Key resolution (`key_for`): HEARTHLOOM_API_KEY
    /// in the shell > for the node here, the one in ~/.hearthloom/.env > the
    /// keychain/file key `hearthloom auth login` stored for this exact base
    /// URL.
    pub fn with_url(home: Home, url: Option<String>) -> Result<Self> {
        let shell = shell_key();
        // Config::load also pulls ~/.hearthloom/.env into the process
        // env — including HEARTHLOOM_API_KEY on bootstrapped installs.
        let config = Config::load(&home.config_dir())?;
        let remote = url.is_some();
        // A daemon bound to every interface is still dialled on loopback.
        let host = match config.daemon.host.as_str() {
            "0.0.0.0" | "::" | "[::]" => "127.0.0.1",
            host => host,
        };
        let base_url = url
            .map(|u| u.trim_end_matches('/').to_string())
            .unwrap_or_else(|| format!("http://{host}:{}", config.daemon.port));
        let mut headers = reqwest::header::HeaderMap::new();
        let here = !remote || is_here(&base_url, host);
        let key = key_for(shell, key_in_env(), here, || {
            crate::ops::stored_key(&base_url)
        });
        if let Some(key) = &key {
            if let Ok(value) = format!("Bearer {key}").parse() {
                headers.insert(reqwest::header::AUTHORIZATION, value);
            }
        }
        Ok(Client {
            base_url,
            remote,
            key,
            http: reqwest::Client::builder()
                // Deep queries and big ingests are legitimately slow.
                .timeout(Duration::from_secs(600))
                .default_headers(headers)
                .build()?,
            home,
        })
    }

    /// Stream a response body to disk (the export zip).
    pub async fn download(&self, path: &str, out: &std::path::Path) -> Result<()> {
        let resp = self
            .http
            .get(format!("{}{}", self.base_url, path))
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(anyhow!("{} answered {}", path, resp.status()));
        }
        let bytes = resp.bytes().await?;
        std::fs::write(out, &bytes)?;
        Ok(())
    }

    /// The key every request carries.
    pub fn key(&self) -> Option<&str> {
        self.key.as_deref()
    }

    pub fn is_remote(&self) -> bool {
        self.remote
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub async fn daemon_running(&self) -> bool {
        self.look().await == Found::Up
    }

    async fn look(&self) -> Found {
        let asked = self
            .http
            .get(format!("{}/health", self.base_url))
            .timeout(Duration::from_millis(1500))
            .send()
            .await;
        match asked {
            // refusing this key or busy, it is there: the command itself
            // gets its answer, and says it
            Ok(_) => Found::Up,
            Err(e) if e.is_timeout() => Found::Slow,
            Err(_) => Found::Nothing,
        }
    }

    /// What a slow daemon comes to, in up to half a minute: Nothing once it
    /// has been gone for two seconds (one that a service manager starts again
    /// is back by then).
    async fn wait_for_it(&self) -> Found {
        let mut gone = 0;
        let started = std::time::Instant::now();
        // one that has just gone is seen out, however late it went
        while gone > 0 || started.elapsed() < Duration::from_secs(30) {
            match self.look().await {
                Found::Up => return Found::Up,
                Found::Slow => gone = 0,
                Found::Nothing => {
                    gone += 1;
                    if gone == 10 {
                        return Found::Nothing;
                    }
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
            }
        }
        Found::Slow
    }

    /// Make sure a daemon is up, spawning one detached if necessary.
    pub async fn ensure_daemon(&self) -> Result<()> {
        if self.remote {
            return Ok(()); // someone else's machine — never spawn here
        }
        match self.look().await {
            Found::Up => return Ok(()),
            // busy, or still starting: another beside it would only find
            // the port taken
            Found::Slow => match self.wait_for_it().await {
                Found::Up => return Ok(()),
                Found::Slow => {
                    return Err(anyhow!(
                        "the daemon at {} is running but doesn't answer; try again in a moment, \
                         or see {}",
                        self.base_url,
                        self.home.daemon_log_path().display()
                    ))
                }
                Found::Nothing => {}
            },
            Found::Nothing => {}
        }
        let exe = std::env::current_exe().context("locating hearthloom binary")?;
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.home.daemon_log_path())
            .context("opening daemon.log")?;
        Command::new(exe)
            .args(["daemon", "run"])
            .stdin(Stdio::null())
            .stdout(Stdio::from(log.try_clone()?))
            .stderr(Stdio::from(log))
            .spawn()
            .context("spawning daemon")?;
        eprintln!("(started hearthloom daemon at {})", self.base_url);

        for _ in 0..40 {
            tokio::time::sleep(Duration::from_millis(200)).await;
            if self.daemon_running().await {
                return Ok(());
            }
        }
        Err(anyhow!(
            "daemon failed to start; see {}",
            self.home.daemon_log_path().display()
        ))
    }

    pub async fn get(&self, path: &str, query: &[(&str, String)]) -> Result<Value> {
        self.ensure_daemon().await?;
        let resp = self
            .http
            .get(format!("{}{}", self.base_url, path))
            .query(query)
            .send()
            .await?;
        Self::decode(resp).await
    }

    pub async fn post(&self, path: &str, body: &Value) -> Result<Value> {
        self.ensure_daemon().await?;
        let resp = self
            .http
            .post(format!("{}{}", self.base_url, path))
            .json(body)
            .send()
            .await?;
        Self::decode(resp).await
    }

    /// POST raw bytes (the ember package upload).
    pub async fn post_bytes(&self, path: &str, body: Vec<u8>) -> Result<Value> {
        self.ensure_daemon().await?;
        let resp = self
            .http
            .post(format!("{}{}", self.base_url, path))
            .body(body)
            .send()
            .await?;
        Self::decode(resp).await
    }

    pub async fn post_bytes_query(
        &self,
        path: &str,
        query: &[(&str, String)],
        body: Vec<u8>,
    ) -> Result<Value> {
        self.ensure_daemon().await?;
        let resp = self
            .http
            .post(format!("{}{}", self.base_url, path))
            .query(query)
            .body(body)
            .send()
            .await?;
        Self::decode(resp).await
    }

    pub async fn delete(&self, path: &str, query: &[(&str, String)]) -> Result<Value> {
        self.ensure_daemon().await?;
        let resp = self
            .http
            .delete(format!("{}{}", self.base_url, path))
            .query(query)
            .send()
            .await?;
        Self::decode(resp).await
    }

    /// DELETE with a JSON body (routes that want `{actor}`, e.g. unpairing).
    pub async fn delete_json(&self, path: &str, body: &Value) -> Result<Value> {
        self.ensure_daemon().await?;
        let resp = self
            .http
            .delete(format!("{}{}", self.base_url, path))
            .json(body)
            .send()
            .await?;
        Self::decode(resp).await
    }

    async fn decode(resp: reqwest::Response) -> Result<Value> {
        let status = resp.status();
        let value: Value = resp
            .json()
            .await
            .with_context(|| format!("bad response ({status})"))?;
        if !status.is_success() {
            let message = value
                .get("error")
                .and_then(|e| e.as_str())
                .unwrap_or("unknown error");
            return Err(anyhow!("{status}: {message}"));
        }
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// THE KEY OF THE NODE HERE NEVER LEAVES THIS COMPUTER, and doesn't stand
    /// in the way of another node's own.
    #[test]
    fn test_each_node_gets_its_own_key() {
        let key = |k: &str| Some(k.to_string());
        let stored = || key("kept");
        assert_eq!(key_for(None, key("env file"), false, stored), key("kept"));
        assert_eq!(key_for(None, key("env file"), false, || None), None);
        assert_eq!(
            key_for(None, key("env file"), true, stored),
            key("env file")
        );
        // said in the shell: that one, wherever
        assert_eq!(
            key_for(key("shell"), key("shell"), false, stored),
            key("shell")
        );

        for at in [
            "http://127.0.0.1:43278",
            "http://localhost:1",
            "http://[::1]:1",
        ] {
            assert!(is_here(at, "127.0.0.1"), "{at}");
        }
        assert!(is_here("http://100.64.0.1:43278", "100.64.0.1"));
        for at in [
            "https://brain.example.com",
            "http://127.0.0.1.example.com",
            "",
        ] {
            assert!(!is_here(at, "127.0.0.1"), "{at}");
        }
    }

    /// A daemon too busy to answer is never taken for none: another would
    /// be started beside it.
    #[tokio::test]
    async fn test_a_slow_daemon_is_not_a_missing_one() {
        let tmp = tempfile::tempdir().unwrap();
        let silent = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = format!("http://{}", silent.local_addr().unwrap());
        let client = Client::with_url(Home::at(tmp.path()), Some(at)).unwrap();
        assert_eq!(client.look().await, Found::Slow);
        // gone while it was waited for: one may be started
        drop(silent);
        assert_eq!(client.look().await, Found::Nothing);
        assert_eq!(client.wait_for_it().await, Found::Nothing);

        // one that refuses this key is there all the same
        let refuses = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = format!("http://{}", refuses.local_addr().unwrap());
        tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let (mut s, _) = refuses.accept().await.unwrap();
            let _ = s.read(&mut [0; 2048]).await;
            let _ = s
                .write_all(b"HTTP/1.1 401 Unauthorized\r\ncontent-length: 0\r\n\r\n")
                .await;
        });
        let client = Client::with_url(Home::at(tmp.path()), Some(at)).unwrap();
        assert_eq!(client.look().await, Found::Up);
    }
}
