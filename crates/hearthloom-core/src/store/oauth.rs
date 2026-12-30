//! OAuth clients and tokens (v84): what lets an MCP client that can't
//! send an API key (ChatGPT) — or one that prefers OAuth (claude.ai,
//! Claude Code, Codex) — reach `/mcp` as one of the owner's connections.
//! The authorization server itself lives in the daemon (`oauth.rs`); this
//! is its storage.
//!
//! A client is pre-registered by the owner for ONE agent-bound API key
//! and a kind that fixes the redirect addresses it may use. Every token
//! issued for it carries that key's claims, looked up again on every
//! request — so revoking the key, the client, or stopping the key's agent
//! cuts every token at once. Client secrets and tokens are 32 random bytes;
//! only their SHA-256 is stored. NODE-LOCAL: like `api_keys` and
//! `sessions`, these tables never sync and never export — they hold
//! credentials, and a token is valid only on the node that issued it.

use anyhow::{anyhow, Result};
use rusqlite::OptionalExtension;
use serde::Serialize;
use sha2::{Digest, Sha256};

use super::{record_mutation, Actor, ApiKeyClaims, Store};
use crate::time::now_utc;

/// The kinds of client, each with its own redirect rule
/// (`redirect_allowed`).
pub const OAUTH_CLIENT_KINDS: &[&str] = &["chatgpt", "claude", "local", "other"];

/// An access token lives an hour.
pub const ACCESS_TOKEN_SECS: i64 = 3600;

/// A refresh token lives 30 days from when it was issued; each use
/// replaces it with a new one (rotation).
pub const REFRESH_TOKEN_DAYS: i64 = 30;

/// ChatGPT's stable callback (used when the server returns `iss`).
const CHATGPT_STABLE: &str = "https://chatgpt.com/connector_platform_oauth_redirect";
/// ChatGPT's per-connector callback: `…/connector/oauth/{callback_id}`.
const CHATGPT_PER_CONNECTOR: &str = "https://chatgpt.com/connector/oauth/";
/// claude.ai's callbacks (either domain).
const CLAUDE_CALLBACKS: &[&str] = &[
    "https://claude.ai/api/mcp/auth_callback",
    "https://claude.com/api/mcp/auth_callback",
];

/// One registered client. Never carries its secret.
#[derive(Debug, Clone, Serialize)]
pub struct OAuthClientRow {
    pub client_id: String,
    pub kind: String,
    /// The one exact redirect address of an `other` client.
    pub redirect_uri: Option<String>,
    /// The API key every token of this client stands for.
    pub key_id: String,
    pub name: String,
    pub created_at: String,
    pub created_by: String,
    pub revoked_at: Option<String>,
    pub last_used_at: Option<String>,
}

/// What a set of tokens is issued for.
#[derive(Debug, Clone)]
pub struct OAuthGrant {
    pub client_id: String,
    pub key_id: String,
    pub scope: String,
    pub resource: Option<String>,
}

/// A fresh access + refresh token pair (plaintext: the only time it
/// exists).
#[derive(Debug, Clone)]
pub struct IssuedTokens {
    pub access_token: String,
    pub refresh_token: String,
    pub expires_in: i64,
    pub scope: String,
    pub family: String,
}

/// What presenting a refresh token came to.
#[derive(Debug)]
pub enum RefreshOutcome {
    Issued(IssuedTokens),
    /// Unknown, expired, another client's, its key or client revoked, or
    /// for another resource.
    Invalid,
    /// A refresh token that was already used (or revoked) came back: the
    /// whole family is revoked (RFC 9700 §4.14.2).
    Reused,
}

fn hash_of(secret: &str) -> String {
    format!("{:x}", Sha256::digest(secret.as_bytes()))
}

/// Constant-time equality of two strings of equal length (hashes).
fn same(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// `bytes` random bytes from the system, base64url without padding, after
/// `prefix` (which marks the secret as ours in configs and scanners).
pub fn random_secret(prefix: &str, bytes: usize) -> Result<String> {
    let mut buf = vec![0u8; bytes];
    getrandom::fill(&mut buf).map_err(|e| anyhow!("no randomness from the system: {e}"))?;
    Ok(format!("{prefix}{}", base64url(&buf)))
}

/// base64url, no padding (RFC 4648 §5).
pub fn base64url(bytes: &[u8]) -> String {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(A[(n >> 18) as usize & 63] as char);
        out.push(A[(n >> 12) as usize & 63] as char);
        if chunk.len() > 1 {
            out.push(A[(n >> 6) as usize & 63] as char);
        }
        if chunk.len() > 2 {
            out.push(A[n as usize & 63] as char);
        }
    }
    out
}

fn stamp_in(secs: i64) -> String {
    (chrono::Utc::now() + chrono::Duration::seconds(secs))
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string()
}

/// Is `uri` an https address fit to be an `other` client's one exact
/// redirect: https, a host, no user info, no fragment, nothing a browser
/// would read differently (spaces, backslashes, controls)?
pub fn redirect_registrable(uri: &str) -> bool {
    let Some(rest) = uri.strip_prefix("https://") else {
        return false;
    };
    let authority = rest.split(['/', '?']).next().unwrap_or("");
    uri.len() <= 512
        && !authority.is_empty()
        && !authority.contains('@')
        && !authority.starts_with(':')
        && uri
            .chars()
            .all(|c| c.is_ascii_graphic() && !matches!(c, '#' | '\\' | '<' | '>' | '"' | '`'))
}

/// May a client of `kind` (with `registered` as its one address, for
/// `other`) send the owner back to `uri`? Exact strings, never a prefix
/// or a host match: `https://chatgpt.com.evil.example/` and
/// `http://localhost.evil.example/` are someone else's.
pub fn redirect_allowed(kind: &str, registered: Option<&str>, uri: &str) -> bool {
    match kind {
        "chatgpt" => {
            uri == CHATGPT_STABLE
                || uri.strip_prefix(CHATGPT_PER_CONNECTOR).is_some_and(|id| {
                    (1..=128).contains(&id.len())
                        && id
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
                })
        }
        "claude" => CLAUDE_CALLBACKS.contains(&uri),
        "local" => loopback_redirect(uri),
        "other" => registered.is_some_and(|r| r == uri),
        _ => false,
    }
}

/// `http://localhost:<port>[/<path>]` or `http://127.0.0.1:<port>[/<path>]`,
/// any port (RFC 8252 §7.3 — Claude Code and Codex listen on one of their
/// own), a plain path and no query or fragment.
fn loopback_redirect(uri: &str) -> bool {
    let Some(rest) = uri
        .strip_prefix("http://localhost:")
        .or_else(|| uri.strip_prefix("http://127.0.0.1:"))
    else {
        return false;
    };
    let digits = rest.chars().take_while(|c| c.is_ascii_digit()).count();
    let (port, path) = rest.split_at(digits);
    let port_ok = (1..=5).contains(&port.len())
        && !port.starts_with('0')
        && port.parse::<u32>().is_ok_and(|p| p <= 65535);
    port_ok
        && uri.len() <= 512
        && (path.is_empty()
            || (path.starts_with('/')
                && path.chars().all(|c| {
                    c.is_ascii_alphanumeric() || matches!(c, '/' | '-' | '_' | '.' | '~' | '%')
                })))
}

fn row_to_client(row: &rusqlite::Row) -> rusqlite::Result<OAuthClientRow> {
    Ok(OAuthClientRow {
        client_id: row.get(0)?,
        kind: row.get(1)?,
        redirect_uri: row.get(2)?,
        key_id: row.get(3)?,
        name: row.get(4)?,
        created_at: row.get(5)?,
        created_by: row.get(6)?,
        revoked_at: row.get(7)?,
        last_used_at: row.get(8)?,
    })
}

const CLIENT_COLS: &str = "client_id, kind, redirect_uri, key_id, name, created_at, created_by, \
                           revoked_at, last_used_at";

/// A live client whose key is live too (not revoked, not expired).
const CLIENT_LIVE: &str = "c.revoked_at IS NULL AND EXISTS (SELECT 1 FROM api_keys k
     WHERE k.id = c.key_id AND k.revoked_at IS NULL
       AND (k.expires_at IS NULL OR k.expires_at > ?2))";

impl Store {
    /// Register a client for an agent-bound key. Returns the row and the
    /// client secret — the only time it is available.
    pub fn oauth_client_create(
        &self,
        actor: &Actor,
        key_id: &str,
        kind: &str,
        redirect_uri: Option<&str>,
        name: Option<&str>,
    ) -> Result<(OAuthClientRow, String)> {
        if !OAUTH_CLIENT_KINDS.contains(&kind) {
            return Err(anyhow!(
                "unknown client kind {kind:?} (valid: {})",
                OAUTH_CLIENT_KINDS.join(", ")
            ));
        }
        let redirect_uri = redirect_uri.map(str::trim).filter(|r| !r.is_empty());
        match (kind, redirect_uri) {
            ("other", None) => {
                return Err(anyhow!(
                    "an `other` client needs its one exact https redirect address"
                ))
            }
            ("other", Some(uri)) if !redirect_registrable(uri) => {
                return Err(anyhow!(
                    "the redirect address must be one exact https address with no fragment"
                ))
            }
            ("other", Some(_)) => {}
            (_, Some(_)) => {
                return Err(anyhow!(
                    "only an `other` client takes a redirect address — a {kind} client's are fixed"
                ))
            }
            (_, None) => {}
        }
        let key = self
            .api_key(key_id)?
            .ok_or_else(|| anyhow!("no key {key_id:?}"))?;
        if key.revoked_at.is_some() {
            return Err(anyhow!("that key is revoked"));
        }
        if key
            .expires_at
            .as_deref()
            .is_some_and(|at| at <= now_utc().as_str())
        {
            return Err(anyhow!("that key has expired"));
        }
        if !key.grants.as_ref().is_some_and(|g| g.agent.is_some()) {
            return Err(anyhow!(
                "an OAuth client stands for a connection's key — one bound to an agent"
            ));
        }
        let name = name
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .unwrap_or(&key.name)
            .chars()
            .take(80)
            .collect::<String>();
        let client_id = random_secret("hlc_", 16)?;
        let secret = random_secret("hlcs_", 32)?;
        let now = now_utc();
        {
            let conn = self.lock();
            conn.execute(
                "INSERT INTO oauth_clients (client_id, secret_hash, kind, redirect_uri, key_id,
                                            name, created_at, created_by)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                rusqlite::params![
                    client_id,
                    hash_of(&secret),
                    kind,
                    redirect_uri,
                    key_id,
                    name,
                    now,
                    actor.actor
                ],
            )?;
            record_mutation(
                &conn,
                actor,
                "oauth_client_created",
                &format!("oauth_client_created:{client_id}"),
                &serde_json::json!({"client_id": client_id, "kind": kind, "key_id": key_id}),
            )?;
        }
        let row = self
            .oauth_client(&client_id)?
            .ok_or_else(|| anyhow!("client vanished after insert"))?;
        Ok((row, secret))
    }

    /// One client, revoked or not.
    pub fn oauth_client(&self, client_id: &str) -> Result<Option<OAuthClientRow>> {
        let conn = self.lock();
        conn.query_row(
            &format!("SELECT {CLIENT_COLS} FROM oauth_clients WHERE client_id = ?1"),
            [client_id],
            row_to_client,
        )
        .optional()
        .map_err(Into::into)
    }

    /// A client that may take part in a sign-in now: not revoked, its key
    /// live. None otherwise.
    pub fn oauth_client_live(&self, client_id: &str) -> Result<Option<OAuthClientRow>> {
        let conn = self.lock();
        conn.query_row(
            &format!(
                "SELECT {CLIENT_COLS} FROM oauth_clients c WHERE c.client_id = ?1 AND {CLIENT_LIVE}"
            ),
            rusqlite::params![client_id, now_utc()],
            row_to_client,
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn oauth_clients(&self) -> Result<Vec<OAuthClientRow>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(&format!(
            "SELECT {CLIENT_COLS} FROM oauth_clients ORDER BY created_at DESC, client_id"
        ))?;
        let rows = stmt.query_map([], row_to_client)?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(Into::into)
    }

    /// Revoke a client and every token it holds. False = no live client.
    pub fn oauth_client_revoke(&self, actor: &Actor, client_id: &str) -> Result<bool> {
        let now = now_utc();
        let conn = self.lock();
        let tx = conn.unchecked_transaction()?;
        let changed = tx.execute(
            "UPDATE oauth_clients SET revoked_at = ?2 WHERE client_id = ?1 AND revoked_at IS NULL",
            rusqlite::params![client_id, now],
        )?;
        if changed == 0 {
            return Ok(false);
        }
        tx.execute(
            "UPDATE oauth_tokens SET revoked_at = ?2 WHERE client_id = ?1 AND revoked_at IS NULL",
            rusqlite::params![client_id, now],
        )?;
        record_mutation(
            &tx,
            actor,
            "oauth_client_revoked",
            &format!("oauth_client_revoked:{client_id}"),
            &serde_json::json!({"client_id": client_id}),
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// A connection's key was replaced: every live client that stood for
    /// one of its keys (`from`) now stands for `to`, and every token those
    /// clients held is revoked in the same transaction — the app signs in
    /// again (the owner's yes on the consent page) before it reads under
    /// the new key's grants. The client id and secret stay as they were,
    /// so nothing has to be pasted into the app again. Returns the clients
    /// moved.
    pub fn oauth_clients_repoint(
        &self,
        actor: &Actor,
        from: &[String],
        to: &str,
    ) -> Result<Vec<String>> {
        if from.is_empty() {
            return Ok(Vec::new());
        }
        let key = self.api_key(to)?.ok_or_else(|| anyhow!("no key {to:?}"))?;
        if key.revoked_at.is_some() || !key.grants.as_ref().is_some_and(|g| g.agent.is_some()) {
            return Err(anyhow!(
                "an OAuth client moves only to a live key bound to an agent"
            ));
        }
        let now = now_utc();
        let conn = self.lock();
        let tx = conn.unchecked_transaction()?;
        let mut moved = Vec::new();
        {
            let mut stmt = tx.prepare(
                "SELECT client_id FROM oauth_clients
                 WHERE key_id = ?1 AND key_id != ?2 AND revoked_at IS NULL",
            )?;
            for old in from {
                let ids = stmt.query_map(rusqlite::params![old, to], |r| r.get::<_, String>(0))?;
                for id in ids {
                    moved.push(id?);
                }
            }
        }
        for client_id in &moved {
            tx.execute(
                "UPDATE oauth_clients SET key_id = ?2 WHERE client_id = ?1",
                rusqlite::params![client_id, to],
            )?;
            tx.execute(
                "UPDATE oauth_tokens SET revoked_at = ?2 WHERE client_id = ?1 AND revoked_at IS NULL",
                rusqlite::params![client_id, now],
            )?;
            record_mutation(
                &tx,
                actor,
                "oauth_client_repointed",
                &format!("oauth_client_repointed:{client_id}:{to}"),
                &serde_json::json!({"client_id": client_id, "key_id": to}),
            )?;
        }
        tx.commit()?;
        Ok(moved)
    }

    /// Authenticate a client by its secret (constant-time on the hashes).
    /// None = unknown, wrong secret, revoked, or its key isn't live.
    pub fn oauth_client_verify(
        &self,
        client_id: &str,
        secret: &str,
    ) -> Result<Option<OAuthClientRow>> {
        let now = now_utc();
        let conn = self.lock();
        let found: Option<(String, OAuthClientRow)> = conn
            .query_row(
                &format!(
                    "SELECT c.secret_hash, {CLIENT_COLS} FROM oauth_clients c
                     WHERE c.client_id = ?1 AND {CLIENT_LIVE}"
                ),
                rusqlite::params![client_id, now],
                |row| {
                    let hash: String = row.get(0)?;
                    let client = OAuthClientRow {
                        client_id: row.get(1)?,
                        kind: row.get(2)?,
                        redirect_uri: row.get(3)?,
                        key_id: row.get(4)?,
                        name: row.get(5)?,
                        created_at: row.get(6)?,
                        created_by: row.get(7)?,
                        revoked_at: row.get(8)?,
                        last_used_at: row.get(9)?,
                    };
                    Ok((hash, client))
                },
            )
            .optional()?;
        // compare against a hash even when no client matched, so the
        // answer takes as long either way
        let presented = hash_of(secret);
        let stored = found
            .as_ref()
            .map_or_else(|| hash_of("no client"), |(h, _)| h.clone());
        let ok = same(&presented, &stored) && found.is_some();
        if !ok {
            return Ok(None);
        }
        conn.execute(
            "UPDATE oauth_clients SET last_used_at = ?2 WHERE client_id = ?1",
            rusqlite::params![client_id, now],
        )?;
        Ok(found.map(|(_, c)| c))
    }

    /// Issue an access + refresh token pair for `grant`, in `family` (a
    /// refresh's) or a new one (an authorization code's).
    pub fn oauth_issue(&self, grant: &OAuthGrant, family: Option<&str>) -> Result<IssuedTokens> {
        let conn = self.lock();
        let tx = conn.unchecked_transaction()?;
        let issued = issue_in(&tx, grant, family)?;
        tx.commit()?;
        Ok(issued)
    }

    /// Exchange a refresh token: rotate it (the old one is marked replaced
    /// and can never be used again) and issue a new pair in its family.
    /// A token that was already replaced or revoked revokes the family.
    pub fn oauth_refresh(
        &self,
        client_id: &str,
        refresh_token: &str,
        resource: Option<&str>,
    ) -> Result<RefreshOutcome> {
        let now = now_utc();
        let conn = self.lock();
        let tx = conn.unchecked_transaction()?;
        type Found = (
            String,
            String,
            String,
            String,
            Option<String>,
            String,
            Option<String>,
            Option<String>,
        );
        let found: Option<Found> = tx
            .query_row(
                "SELECT client_id, key_id, family_id, scope, resource, expires_at, revoked_at,
                        replaced_by
                 FROM oauth_tokens WHERE token_hash = ?1 AND kind = 'refresh'",
                [hash_of(refresh_token)],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                        r.get(7)?,
                    ))
                },
            )
            .optional()?;
        let Some((owner, key_id, family, scope, held_resource, expires, revoked, replaced)) = found
        else {
            return Ok(RefreshOutcome::Invalid);
        };
        if owner != client_id {
            // another client's token: say nothing about it, change nothing
            return Ok(RefreshOutcome::Invalid);
        }
        if revoked.is_some() || replaced.is_some() {
            tx.execute(
                "UPDATE oauth_tokens SET revoked_at = ?2 WHERE family_id = ?1 AND revoked_at IS NULL",
                rusqlite::params![family, now],
            )?;
            tx.commit()?;
            return Ok(RefreshOutcome::Reused);
        }
        if expires.as_str() <= now.as_str() {
            return Ok(RefreshOutcome::Invalid);
        }
        if let (Some(asked), Some(held)) = (resource, held_resource.as_deref()) {
            if asked != held {
                return Ok(RefreshOutcome::Invalid);
            }
        }
        let live: bool = tx
            .query_row(
                &format!("SELECT EXISTS (SELECT 1 FROM oauth_clients c WHERE c.client_id = ?1 AND {CLIENT_LIVE})"),
                rusqlite::params![client_id, now],
                |r| r.get(0),
            )?;
        if !live {
            return Ok(RefreshOutcome::Invalid);
        }
        let grant = OAuthGrant {
            client_id: client_id.to_string(),
            key_id,
            scope,
            resource: held_resource,
        };
        let issued = issue_in(&tx, &grant, Some(&family))?;
        tx.execute(
            "UPDATE oauth_tokens SET replaced_by = ?2 WHERE token_hash = ?1",
            rusqlite::params![hash_of(refresh_token), hash_of(&issued.refresh_token)],
        )?;
        tx.commit()?;
        Ok(RefreshOutcome::Issued(issued))
    }

    /// The claims an OAuth ACCESS token stands for: its key's, looked up
    /// now — the token not expired or revoked, its client not revoked, its
    /// key not revoked or expired. Returns the claims and the client id.
    pub fn oauth_access_claims(&self, token: &str) -> Result<Option<(ApiKeyClaims, String)>> {
        let now = now_utc();
        let conn = self.lock();
        let found: Option<(String, String, String, Option<String>, String)> = conn
            .query_row(
                "SELECT k.id, k.name, k.scopes, k.grants, t.client_id
                 FROM oauth_tokens t
                 JOIN oauth_clients c ON c.client_id = t.client_id
                 JOIN api_keys k ON k.id = t.key_id AND k.id = c.key_id
                 WHERE t.token_hash = ?1 AND t.kind = 'access'
                   AND t.revoked_at IS NULL AND t.expires_at > ?2
                   AND c.revoked_at IS NULL
                   AND k.revoked_at IS NULL AND (k.expires_at IS NULL OR k.expires_at > ?2)",
                rusqlite::params![hash_of(token), now],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?;
        let Some((id, name, scopes, grants, client_id)) = found else {
            return Ok(None);
        };
        conn.execute(
            "UPDATE api_keys SET last_used_at = ?2 WHERE id = ?1",
            rusqlite::params![id, now],
        )?;
        Ok(Some((
            ApiKeyClaims {
                id,
                name,
                scopes: serde_json::from_str(&scopes).unwrap_or_default(),
                // as verify_api_key: unparseable grants read as deny-all
                grants: grants.map(|raw| serde_json::from_str(&raw).unwrap_or_default()),
            },
            client_id,
        )))
    }

    /// RFC 7009: revoke a token this client holds. A refresh token takes
    /// its whole family with it; an access token only itself. Another
    /// client's token, or an unknown one, changes nothing (and the caller
    /// answers 200 all the same).
    pub fn oauth_revoke_token(&self, client_id: &str, token: &str) -> Result<()> {
        let now = now_utc();
        let conn = self.lock();
        let found: Option<(String, String)> = conn
            .query_row(
                "SELECT kind, family_id FROM oauth_tokens WHERE token_hash = ?1 AND client_id = ?2",
                rusqlite::params![hash_of(token), client_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        match found {
            Some((kind, family)) if kind == "refresh" => {
                conn.execute(
                    "UPDATE oauth_tokens SET revoked_at = ?2 WHERE family_id = ?1 AND revoked_at IS NULL",
                    rusqlite::params![family, now],
                )?;
            }
            Some(_) => {
                conn.execute(
                    "UPDATE oauth_tokens SET revoked_at = ?2 WHERE token_hash = ?1 AND revoked_at IS NULL",
                    rusqlite::params![hash_of(token), now],
                )?;
            }
            None => {}
        }
        Ok(())
    }

    /// Revoke every token of a family (an authorization code used twice).
    pub fn oauth_revoke_family(&self, family: &str) -> Result<()> {
        let conn = self.lock();
        conn.execute(
            "UPDATE oauth_tokens SET revoked_at = ?2 WHERE family_id = ?1 AND revoked_at IS NULL",
            rusqlite::params![family, now_utc()],
        )?;
        Ok(())
    }
}

/// Mint a pair inside `tx`, dropping tokens that expired a day ago or more
/// (a revoked refresh token is kept until it expires: its reuse must still
/// be recognised).
fn issue_in(
    tx: &rusqlite::Transaction,
    grant: &OAuthGrant,
    family: Option<&str>,
) -> Result<IssuedTokens> {
    let access = random_secret("hloa_", 32)?;
    let refresh = random_secret("hlor_", 32)?;
    let family = match family {
        Some(f) => f.to_string(),
        None => random_secret("hlof_", 16)?,
    };
    let now = now_utc();
    tx.execute(
        "DELETE FROM oauth_tokens WHERE expires_at < ?1",
        [stamp_in(-86_400)],
    )?;
    for (hash, kind, expires) in [
        (hash_of(&access), "access", stamp_in(ACCESS_TOKEN_SECS)),
        (
            hash_of(&refresh),
            "refresh",
            stamp_in(REFRESH_TOKEN_DAYS * 86_400),
        ),
    ] {
        tx.execute(
            "INSERT INTO oauth_tokens (token_hash, kind, client_id, key_id, family_id, scope,
                                       resource, expires_at, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            rusqlite::params![
                hash,
                kind,
                grant.client_id,
                grant.key_id,
                family,
                grant.scope,
                grant.resource,
                expires,
                now
            ],
        )?;
    }
    Ok(IssuedTokens {
        access_token: access,
        refresh_token: refresh,
        expires_in: ACCESS_TOKEN_SECS,
        scope: grant.scope.clone(),
        family,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{Access, KeyGrants};

    fn store() -> (tempfile::TempDir, Store) {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(&tmp.path().join("db.sqlite")).unwrap();
        (tmp, store)
    }

    fn owner() -> Actor {
        Actor::new("human:owner")
    }

    fn agent_key(store: &Store) -> String {
        let grants = KeyGrants {
            memory: Access::Read,
            agent: Some("ag_0123456789abcdef".into()),
            ..Default::default()
        };
        store
            .create_api_key_scoped(&owner(), "agent:helper", &[], None, Some(&grants))
            .unwrap()
            .0
            .id
    }

    #[test]
    fn test_redirects_follow_the_kind() {
        let ok = |kind: &str, uri: &str| redirect_allowed(kind, None, uri);
        assert!(ok(
            "chatgpt",
            "https://chatgpt.com/connector_platform_oauth_redirect"
        ));
        assert!(ok(
            "chatgpt",
            "https://chatgpt.com/connector/oauth/abc_DEF-123"
        ));
        for bad in [
            "https://chatgpt.com.evil.example/connector_platform_oauth_redirect",
            "https://chatgpt.com/connector/oauth/",
            "https://chatgpt.com/connector/oauth/a/b",
            "https://chatgpt.com/connector/oauth/a?x=1",
            "http://chatgpt.com/connector_platform_oauth_redirect",
            "https://chatgpt.com/connector_platform_oauth_redirect/",
            &format!("https://chatgpt.com/connector/oauth/{}", "a".repeat(129)),
        ] {
            assert!(!ok("chatgpt", bad), "{bad}");
        }
        assert!(ok("claude", "https://claude.ai/api/mcp/auth_callback"));
        assert!(ok("claude", "https://claude.com/api/mcp/auth_callback"));
        assert!(!ok(
            "claude",
            "https://claude.ai.evil.example/api/mcp/auth_callback"
        ));
        assert!(!ok(
            "claude",
            "https://chatgpt.com/connector_platform_oauth_redirect"
        ));
        assert!(ok("local", "http://localhost:8080/callback"));
        assert!(ok("local", "http://127.0.0.1:53682/auth/callback"));
        assert!(ok("local", "http://localhost:1"));
        for bad in [
            "http://localhost.evil.example/callback",
            "http://localhost.evil.example:8080/callback",
            "http://localhost:8080@evil.example/callback",
            "http://localhost:99999/callback",
            "http://localhost:/callback",
            "http://localhost:8080/callback?next=x",
            "http://localhost:8080/callback#x",
            "https://localhost:8080/callback",
            "http://127.0.0.2:8080/callback",
            "http://localhost:08080/callback",
        ] {
            assert!(!ok("local", bad), "{bad}");
        }
        let other = Some("https://app.example/oauth/cb");
        assert!(redirect_allowed(
            "other",
            other,
            "https://app.example/oauth/cb"
        ));
        assert!(!redirect_allowed(
            "other",
            other,
            "https://app.example/oauth/cb2"
        ));
        assert!(!redirect_allowed(
            "other",
            None,
            "https://app.example/oauth/cb"
        ));
        assert!(!ok("unknown", "https://app.example/oauth/cb"));
        assert!(redirect_registrable("https://app.example/oauth/cb?x=1"));
        for bad in [
            "http://app.example/cb",
            "https://",
            "https://user@app.example/cb",
            "https://app.example/cb#frag",
            "https://app.example/c b",
            "https://app.example\\cb",
        ] {
            assert!(!redirect_registrable(bad), "{bad}");
        }
    }

    #[test]
    fn test_clients_stand_only_for_agent_keys() {
        let (_tmp, store) = store();
        let plain = store
            .create_api_key(&owner(), "helper", &["read".into()], None)
            .unwrap()
            .0
            .id;
        assert!(store
            .oauth_client_create(&owner(), &plain, "chatgpt", None, None)
            .is_err());
        assert!(store
            .oauth_client_create(&owner(), "ak_missing", "chatgpt", None, None)
            .is_err());
        let key = agent_key(&store);
        assert!(store
            .oauth_client_create(&owner(), &key, "other", None, None)
            .is_err());
        assert!(store
            .oauth_client_create(&owner(), &key, "chatgpt", Some("https://x.example/"), None)
            .is_err());
        assert!(store
            .oauth_client_create(&owner(), &key, "bogus", None, None)
            .is_err());
        let (row, secret) = store
            .oauth_client_create(&owner(), &key, "chatgpt", None, None)
            .unwrap();
        assert_eq!(row.name, "agent:helper");
        assert!(secret.starts_with("hlcs_") && secret.len() >= 45);
        assert!(store
            .oauth_client_verify(&row.client_id, &secret)
            .unwrap()
            .is_some());
        assert!(store
            .oauth_client_verify(&row.client_id, "hlcs_wrong")
            .unwrap()
            .is_none());
        // nothing secret is stored as given
        let conn = store.lock();
        let stored: String = conn
            .query_row(
                "SELECT secret_hash FROM oauth_clients WHERE client_id = ?1",
                [&row.client_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_ne!(stored, secret);
        drop(conn);
        store.revoke_api_key(&owner(), &key).unwrap();
        assert!(store
            .oauth_client_verify(&row.client_id, &secret)
            .unwrap()
            .is_none());
        assert!(store
            .oauth_client_create(&owner(), &key, "chatgpt", None, None)
            .is_err());
    }

    #[test]
    fn test_refresh_rotates_and_reuse_revokes_the_family() {
        let (_tmp, store) = store();
        let key = agent_key(&store);
        let (client, _) = store
            .oauth_client_create(&owner(), &key, "claude", None, None)
            .unwrap();
        let grant = OAuthGrant {
            client_id: client.client_id.clone(),
            key_id: key.clone(),
            scope: "mcp".into(),
            resource: Some("https://node.example/mcp".into()),
        };
        let first = store.oauth_issue(&grant, None).unwrap();
        assert!(store
            .oauth_access_claims(&first.access_token)
            .unwrap()
            .is_some());
        // another client can't use it
        assert!(matches!(
            store
                .oauth_refresh("hlc_other", &first.refresh_token, None)
                .unwrap(),
            RefreshOutcome::Invalid
        ));
        // a different resource can't either
        assert!(matches!(
            store
                .oauth_refresh(
                    &client.client_id,
                    &first.refresh_token,
                    Some("https://elsewhere.example/mcp")
                )
                .unwrap(),
            RefreshOutcome::Invalid
        ));
        let RefreshOutcome::Issued(second) = store
            .oauth_refresh(&client.client_id, &first.refresh_token, None)
            .unwrap()
        else {
            panic!("refresh refused")
        };
        assert_eq!(second.family, first.family);
        assert_ne!(second.refresh_token, first.refresh_token);
        // the old refresh token comes back: the family goes
        assert!(matches!(
            store
                .oauth_refresh(&client.client_id, &first.refresh_token, None)
                .unwrap(),
            RefreshOutcome::Reused
        ));
        assert!(store
            .oauth_access_claims(&second.access_token)
            .unwrap()
            .is_none());
        assert!(store
            .oauth_access_claims(&first.access_token)
            .unwrap()
            .is_none());
        assert!(matches!(
            store
                .oauth_refresh(&client.client_id, &second.refresh_token, None)
                .unwrap(),
            RefreshOutcome::Reused
        ));
    }

    #[test]
    fn test_revoking_the_client_or_the_key_cuts_its_tokens() {
        let (_tmp, store) = store();
        let key = agent_key(&store);
        let (client, _) = store
            .oauth_client_create(&owner(), &key, "local", None, None)
            .unwrap();
        let grant = OAuthGrant {
            client_id: client.client_id.clone(),
            key_id: key.clone(),
            scope: "mcp".into(),
            resource: None,
        };
        let tokens = store.oauth_issue(&grant, None).unwrap();
        let (claims, by) = store
            .oauth_access_claims(&tokens.access_token)
            .unwrap()
            .unwrap();
        assert_eq!(claims.id, key);
        assert_eq!(by, client.client_id);
        assert!(store
            .oauth_client_revoke(&owner(), &client.client_id)
            .unwrap());
        assert!(!store
            .oauth_client_revoke(&owner(), &client.client_id)
            .unwrap());
        assert!(store
            .oauth_access_claims(&tokens.access_token)
            .unwrap()
            .is_none());
        // the key: a second client's tokens die with it
        let (client, _) = store
            .oauth_client_create(&owner(), &key, "local", None, None)
            .unwrap();
        let grant = OAuthGrant {
            client_id: client.client_id.clone(),
            ..grant
        };
        let tokens = store.oauth_issue(&grant, None).unwrap();
        store.revoke_api_key(&owner(), &key).unwrap();
        assert!(store
            .oauth_access_claims(&tokens.access_token)
            .unwrap()
            .is_none());
        assert!(matches!(
            store
                .oauth_refresh(&client.client_id, &tokens.refresh_token, None)
                .unwrap(),
            RefreshOutcome::Invalid
        ));
        // a refresh token is never an access token
        assert!(store
            .oauth_access_claims(&tokens.refresh_token)
            .unwrap()
            .is_none());
    }

    /// A replaced key: the client keeps its id and secret, stands for the
    /// new key, and every token it held is dead — the app signs in again.
    #[test]
    fn test_a_replaced_key_moves_its_clients_and_ends_their_tokens() {
        let (_tmp, store) = store();
        let old = agent_key(&store);
        let (client, secret) = store
            .oauth_client_create(&owner(), &old, "chatgpt", None, None)
            .unwrap();
        let grant = OAuthGrant {
            client_id: client.client_id.clone(),
            key_id: old.clone(),
            scope: "mcp offline_access".into(),
            resource: None,
        };
        let tokens = store.oauth_issue(&grant, None).unwrap();
        let new = agent_key(&store);
        store.revoke_api_key(&owner(), &old).unwrap();
        let moved = store
            .oauth_clients_repoint(&owner(), std::slice::from_ref(&old), &new)
            .unwrap();
        assert_eq!(moved, vec![client.client_id.clone()]);
        let now = store.oauth_client_live(&client.client_id).unwrap().unwrap();
        assert_eq!(now.key_id, new);
        assert!(store
            .oauth_client_verify(&client.client_id, &secret)
            .unwrap()
            .is_some());
        assert!(store
            .oauth_access_claims(&tokens.access_token)
            .unwrap()
            .is_none());
        assert!(matches!(
            store
                .oauth_refresh(&client.client_id, &tokens.refresh_token, None)
                .unwrap(),
            RefreshOutcome::Reused | RefreshOutcome::Invalid
        ));
        // nothing to move, and never onto a key no agent holds
        assert!(store
            .oauth_clients_repoint(&owner(), &[], &new)
            .unwrap()
            .is_empty());
        let plain = store
            .create_api_key_scoped(&owner(), "plain", &["read".into()], None, None)
            .unwrap()
            .0
            .id;
        assert!(store
            .oauth_clients_repoint(&owner(), std::slice::from_ref(&new), &plain)
            .is_err());
        // a revoked client stays where it was
        store
            .oauth_client_revoke(&owner(), &client.client_id)
            .unwrap();
        let third = agent_key(&store);
        assert!(store
            .oauth_clients_repoint(&owner(), &[new], &third)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn test_revocation_endpoint_semantics() {
        let (_tmp, store) = store();
        let key = agent_key(&store);
        let (client, _) = store
            .oauth_client_create(&owner(), &key, "claude", None, None)
            .unwrap();
        let grant = OAuthGrant {
            client_id: client.client_id.clone(),
            key_id: key,
            scope: "mcp".into(),
            resource: None,
        };
        let tokens = store.oauth_issue(&grant, None).unwrap();
        // another client's revocation changes nothing
        store
            .oauth_revoke_token("hlc_other", &tokens.access_token)
            .unwrap();
        assert!(store
            .oauth_access_claims(&tokens.access_token)
            .unwrap()
            .is_some());
        store
            .oauth_revoke_token(&client.client_id, &tokens.refresh_token)
            .unwrap();
        assert!(store
            .oauth_access_claims(&tokens.access_token)
            .unwrap()
            .is_none());
    }

    #[test]
    fn test_base64url() {
        assert_eq!(base64url(b""), "");
        assert_eq!(base64url(b"f"), "Zg");
        assert_eq!(base64url(b"fo"), "Zm8");
        assert_eq!(base64url(b"foo"), "Zm9v");
        assert_eq!(base64url(&[0xfb, 0xff]), "-_8");
    }
}
