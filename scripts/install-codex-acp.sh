#!/bin/sh
# Install the vetted Codex harness for Hearthloom's ACP bridge
# (crates/hearthloom-daemon/src/agents/codex.rs).
#
# What it does, all under your home folder:
#   1. downloads the two pinned npm tarballs —
#      @agentclientprotocol/codex-acp 2.12.1 (the adapter, a Node script) and
#      @openai/codex 0.172.0 for Apple silicon (OpenAI's binary) — and checks
#      each against the sha512 the registry published (and the vetting
#      recorded) before anything is unpacked;
#   2. unpacks them into a versioned folder under
#      ~/.local/lib/hearthloom-codex/, checks the sha256 of the two files
#      that run, and checks the binary's signature (codesign --verify
#      --strict, OpenAI's TeamIdentifier 2DC432GLL2);
#   3. writes the wrapper `codex-app-server` (the binary + --strict-config),
#      makes the whole folder read-only and points `current` at it;
#   4. creates ~/.codex-hearthloom (mode 0700), Codex's own home for
#      Hearthloom, and writes its config.toml from the vetted profile ONLY if
#      there is none (an existing one is left as it is);
#   5. prints the one sign-in command for you to run yourself. Hearthloom
#      never signs in for you and never reads the sign-in.
#
# Hearthloom refuses to run Codex unless the files match these exact
# versions, so an update means vetting the new versions first and changing
# this script and the pins in codex.rs together. Never install @preview.
#
# Run it again any time: a verified install is left as it is.
#
# To undo (only if you want Codex gone):
#   chmod -R u+w ~/.local/lib/hearthloom-codex && rm -rf ~/.local/lib/hearthloom-codex
#   rm -rf ~/.codex-hearthloom   # also removes its sign-in and transcripts
set -eu

ADAPTER_VERSION=2.12.1
ADAPTER_URL=https://registry.npmjs.org/@agentclientprotocol/codex-acp/-/codex-acp-2.12.1.tgz
ADAPTER_SHA512='4RGVK+bI2T7kkcfzj4hkmCtX1bVmoXB1nR2IXmzX9KVCXUY6cj9clHkyuGQBuIs2swr9Tf0AdWcY+5fQaYHpZQ=='
ADAPTER_INDEX_SHA256=df41d2b8fc9d1247c035adcaf73d639c610b579ed84dbe5e6e98f51cc2940827
CODEX_VERSION=0.172.0
CODEX_URL=https://registry.npmjs.org/@openai/codex/-/codex-0.172.0-darwin-arm64.tgz
CODEX_SHA512='B239wE7pGeOmjylfqLymDIwuL4QgQR7pQZc5phHpZ3t8UVkno9AS3dNPEprm7AzZHw3kf2I6Uf+uOFfjGegELQ=='
CODEX_BIN_SHA256=f30a99714dc984876864239ef60563949b1e21421a7c9180422f51fd39186bc6
TEAM_ID=2DC432GLL2

ADAPTER_SCRIPT=adapter/package/dist/index.js
CODEX_BINARY=codex/package/vendor/aarch64-apple-darwin/bin/codex
NAME="codex-acp-$ADAPTER_VERSION-codex-$CODEX_VERSION"

die() {
  echo "install-codex-acp: $*" >&2
  exit 1
}

[ "$(id -u)" != 0 ] || die "run this as yourself, not as root"
: "${HOME:?HOME must be set}"
[ "$(uname -s)" = Darwin ] && [ "$(uname -m)" = arm64 ] ||
  die "the vetted Codex build runs only on Apple silicon Macs"
for tool in curl tar openssl shasum codesign cmp; do
  command -v "$tool" >/dev/null 2>&1 || die "$tool is needed and wasn't found"
done

sha256_of() { shasum -a 256 "$1" | awk '{print $1}'; }
sha512_b64_of() { openssl dgst -sha512 -binary "$1" | openssl base64 -A; }

ROOT="$HOME/.local/lib/hearthloom-codex"
mkdir -p "$ROOT"
ROOT_REAL=$(cd "$ROOT" && pwd -P)
DEST="$ROOT_REAL/$NAME"
# the wrapper names the binary unquoted, so the path must be plain
case "$DEST" in
  *[!A-Za-z0-9._/-]*) die "the install path $DEST has characters the wrapper can't name (only letters, digits, . _ - and /)" ;;
esac

TMP=$(mktemp -d)
STAGE="$ROOT_REAL/.staging-$$"
cleanup() {
  status=$?
  if [ -d "$STAGE" ]; then
    chmod -R u+w "$STAGE" 2>/dev/null || true
    rm -rf "$STAGE"
  fi
  rm -rf "$TMP"
  exit "$status"
}
trap cleanup EXIT
trap 'exit 130' INT TERM

wrapper_text() {
  printf '#!/bin/sh\nexec %s "$@" --strict-config\n' "$1/$CODEX_BINARY"
}

# Is the folder $1 exactly the vetted install (laid out for path $2)?
verify_install() {
  [ -f "$1/$ADAPTER_SCRIPT" ] && [ ! -L "$1/$ADAPTER_SCRIPT" ] || { echo "  missing: $ADAPTER_SCRIPT"; return 1; }
  [ -f "$1/$CODEX_BINARY" ] && [ ! -L "$1/$CODEX_BINARY" ] || { echo "  missing: $CODEX_BINARY"; return 1; }
  [ "$(sha256_of "$1/$ADAPTER_SCRIPT")" = "$ADAPTER_INDEX_SHA256" ] || { echo "  the adapter's script isn't the vetted file"; return 1; }
  [ "$(sha256_of "$1/$CODEX_BINARY")" = "$CODEX_BIN_SHA256" ] || { echo "  the Codex binary isn't the vetted file"; return 1; }
  verify_signature "$1/$CODEX_BINARY" || return 1
  if [ -n "${2:-}" ]; then
    wrapper_text "$2" >"$TMP/wrapper.want"
    [ -f "$1/codex-app-server" ] && [ ! -L "$1/codex-app-server" ] &&
      cmp -s "$TMP/wrapper.want" "$1/codex-app-server" || { echo "  the wrapper is missing or changed"; return 1; }
  fi
  return 0
}

verify_signature() {
  codesign --verify --strict "$1" 2>/dev/null || { echo "  codesign --verify --strict failed"; return 1; }
  team=$(codesign -dv --verbose=2 "$1" 2>&1 | sed -n 's/^TeamIdentifier=//p')
  [ "$team" = "$TEAM_ID" ] || { echo "  signed by team '$team', not $TEAM_ID"; return 1; }
}

if [ -e "$DEST" ]; then
  echo "Checking the install already at $DEST..."
  verify_install "$DEST" "$DEST" ||
    die "$DEST exists but isn't the vetted install. Remove it, then run this again:
  chmod -R u+w '$DEST' && rm -rf '$DEST'"
  echo "It's the vetted install; leaving it as it is."
else
  # each download into a folder of its own; nothing unpacks before its hash matches
  mkdir "$TMP/adapter-dl" "$TMP/codex-dl"
  echo "Downloading @agentclientprotocol/codex-acp $ADAPTER_VERSION..."
  curl -fsSL --proto '=https' --tlsv1.2 -o "$TMP/adapter-dl/adapter.tgz" "$ADAPTER_URL"
  [ "$(sha512_b64_of "$TMP/adapter-dl/adapter.tgz")" = "$ADAPTER_SHA512" ] ||
    die "the adapter's tarball doesn't match the vetted sha512 — nothing was installed"
  echo "Downloading @openai/codex $CODEX_VERSION (darwin-arm64, a large download)..."
  curl -fsSL --proto '=https' --tlsv1.2 -o "$TMP/codex-dl/codex.tgz" "$CODEX_URL"
  [ "$(sha512_b64_of "$TMP/codex-dl/codex.tgz")" = "$CODEX_SHA512" ] ||
    die "the Codex tarball doesn't match the vetted sha512 — nothing was installed"
  echo "Both tarballs match the vetted sha512. Unpacking..."
  mkdir -p "$STAGE/adapter" "$STAGE/codex"
  tar -xzf "$TMP/adapter-dl/adapter.tgz" -C "$STAGE/adapter"
  tar -xzf "$TMP/codex-dl/codex.tgz" -C "$STAGE/codex"
  verify_install "$STAGE" || die "the unpacked files aren't the vetted ones — nothing was installed"
  mv "$STAGE" "$DEST"
  wrapper_text "$DEST" >"$DEST/codex-app-server"
  chmod 0555 "$DEST/codex-app-server"
  chmod -R a-w "$DEST"
  verify_install "$DEST" "$DEST" || die "the install at $DEST didn't verify after it was made read-only"
  echo "Installed and verified: $DEST (read-only)."
fi

# `current` names the install Hearthloom runs
if [ -e "$ROOT_REAL/current" ] && [ ! -L "$ROOT_REAL/current" ]; then
  die "$ROOT_REAL/current exists and isn't a link; move it away and run this again"
fi
ln -sfn "$NAME" "$ROOT_REAL/current"
echo "$ROOT_REAL/current -> $NAME"

# Codex's own home for Hearthloom: its settings, sign-in and transcripts
CODEX_HOME_DIR="$HOME/.codex-hearthloom"
mkdir -p "$CODEX_HOME_DIR"
chmod 700 "$CODEX_HOME_DIR"
if [ -e "$CODEX_HOME_DIR/config.toml" ] || [ -L "$CODEX_HOME_DIR/config.toml" ]; then
  echo "Left your existing $CODEX_HOME_DIR/config.toml as it is."
else
  (
    umask 077
    cat >"$CODEX_HOME_DIR/config.toml" <<'TOML'
# Hearthloom's Codex home: codex-acp 2.12.1 + Codex 0.172.0, read with --strict-config.
cli_auth_credentials_store = "file"      # the sign-in lives in auth.json here

# Defaults for threads the adapter opens without a mode (its title thread).
# Each turn's own mode comes from INITIAL_AGENT_MODE=read-only.
approval_policy = "on-request"           # "untrusted" is refused by Codex 0.172
approvals_reviewer = "user"
sandbox_mode = "read-only"

web_search = "disabled"
allow_login_shell = false
check_for_update_on_startup = false
notify = []
project_root_markers = []                # project config only from the folder's own .codex

[history]
persistence = "none"

[analytics]
enabled = false

[feedback]
enabled = false

[otel]
exporter = "none"
trace_exporter = "none"
metrics_exporter = "none"

[agents]
enabled = false

[cloud.skills]
enabled = false

[skills]
include_instructions = false

[skills.bundled]
enabled = false

[memories]
generate_memories = false
use_memories = false

[shell_environment_policy]
inherit = "core"

[features]
apps = false
plugins = false
remote_plugin = false
plugin_sharing = false
recommended_plugins = false
tool_suggest = false
skill_mcp_dependency_install = false
skill_search = false
hooks = false
multi_agent = false
multi_agent_v2 = false
runtime_agent_instances = false
goals = false
memories = false
external_agent_memory_import = false
image_generation = false
browser_use = false
browser_use_external = false
browser_use_full_cdp_access = false
computer_use = false
in_app_browser = false
shell_snapshot = false
shell_snapshot_v2 = false
unified_exec = false
request_permissions_tool = false
exec_permission_approvals = false
TOML
  )
  echo "Wrote $CODEX_HOME_DIR/config.toml (the vetted profile)."
fi
for refused in .env rules AGENTS.md; do
  if [ -e "$CODEX_HOME_DIR/$refused" ] || [ -L "$CODEX_HOME_DIR/$refused" ]; then
    echo "Note: $CODEX_HOME_DIR/$refused exists; Hearthloom won't run Codex until it's removed."
  fi
done

if [ -e "$CODEX_HOME_DIR/auth.json" ]; then
  echo "Codex is already signed in for Hearthloom."
else
  echo
  echo "Last step — sign in to Codex yourself, in your own terminal:"
  echo
  echo "  CODEX_HOME=$CODEX_HOME_DIR $DEST/$CODEX_BINARY login --device-auth"
  echo
fi
