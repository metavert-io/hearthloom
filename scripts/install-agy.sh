#!/bin/sh
# Install the vetted Antigravity CLI for Hearthloom's Antigravity agents
# (crates/hearthloom-daemon/src/agents/agy.rs).
#
# What it does, all under your home folder:
#   1. downloads Antigravity CLI 1.6.7 for Apple silicon from Google's own
#      download address, which names the version, and checks it against the
#      sha512 Google publishes for it (recorded at the vetting) before
#      anything is unpacked;
#   2. unpacks it into a versioned folder under ~/.local/lib/hearthloom-agy/,
#      checks the program's sha256 and its signature (codesign --verify
#      --strict, Google's TeamIdentifier EQHXZ8M8AV);
#   3. makes the folder read-only and points `current` at it.
#
# It never touches an `agy` you installed yourself, nor ~/.gemini, and never
# signs in. Hearthloom's copy uses the sign-in Antigravity keeps in your login
# keychain: if you haven't signed in yet, the last lines say how.
#
# Hearthloom refuses to run any other version, so an update means vetting the
# new one first and changing this script and the pins in agy.rs together.
#
# Run it again any time: a verified install is left as it is.
#
# To undo (only if you want it gone):
#   chmod -R u+w ~/.local/lib/hearthloom-agy && rm -rf ~/.local/lib/hearthloom-agy
set -eu

VERSION=1.6.7
URL=https://storage.googleapis.com/antigravity-public/antigravity-cli/1.6.7-6098544143237120/darwin-arm/cli_mac_arm64.tar.gz
SHA512=09abca1355013b26cc7a711bd058c5a21318e4ba1a2f29dcef569bb3901e576088f3bcdcc30a0d680e43ce419aad9db336d89226582b897930c570ea68a75852
PROGRAM_SHA256=dc6d00ab3927a299eb2acaab8495966a5546b2b03301f11f4ef174e44ce16aa5
TEAM_ID=EQHXZ8M8AV

die() {
  echo "install-agy: $*" >&2
  exit 1
}

[ "$(id -u)" != 0 ] || die "run this as yourself, not as root"
: "${HOME:?HOME must be set}"
[ "$(uname -s)" = Darwin ] && [ "$(uname -m)" = arm64 ] ||
  die "the vetted Antigravity build runs only on Apple silicon Macs"
for tool in curl tar shasum codesign; do
  command -v "$tool" >/dev/null 2>&1 || die "$tool is needed and wasn't found"
done

ROOT="$HOME/.local/lib/hearthloom-agy"
mkdir -p "$ROOT"
ROOT_REAL=$(cd "$ROOT" && pwd -P)
DEST="$ROOT_REAL/agy-$VERSION"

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

# Is $1 the vetted program?
verify() {
  [ -f "$1" ] && [ ! -L "$1" ] || { echo "  missing: $1"; return 1; }
  [ "$(shasum -a 256 "$1" | awk '{print $1}')" = "$PROGRAM_SHA256" ] ||
    { echo "  it isn't the vetted program"; return 1; }
  codesign --verify --strict "$1" 2>/dev/null || { echo "  codesign --verify --strict failed"; return 1; }
  team=$(codesign -dv --verbose=2 "$1" 2>&1 | sed -n 's/^TeamIdentifier=//p')
  [ "$team" = "$TEAM_ID" ] || { echo "  signed by team '$team', not $TEAM_ID"; return 1; }
}

if [ -e "$DEST" ]; then
  echo "Checking the install already at $DEST..."
  verify "$DEST/agy" ||
    die "$DEST exists but isn't the vetted install. Remove it, then run this again:
  chmod -R u+w '$DEST' && rm -rf '$DEST'"
  echo "It's the vetted install; leaving it as it is."
else
  mkdir "$TMP/dl" "$TMP/out"
  echo "Downloading Antigravity CLI $VERSION (darwin-arm64, a large download)..."
  curl -fsSL --proto '=https' --tlsv1.2 -o "$TMP/dl/agy.tgz" "$URL"
  [ "$(shasum -a 512 "$TMP/dl/agy.tgz" | awk '{print $1}')" = "$SHA512" ] ||
    die "the download doesn't match the vetted sha512 — nothing was installed"
  echo "It matches the vetted sha512. Unpacking..."
  # the one file it holds
  tar -xzf "$TMP/dl/agy.tgz" -C "$TMP/out" antigravity
  mkdir "$STAGE"
  cp "$TMP/out/antigravity" "$STAGE/agy"
  chmod 0555 "$STAGE/agy"
  verify "$STAGE/agy" || die "the unpacked program isn't the vetted one — nothing was installed"
  mv "$STAGE" "$DEST"
fi
chmod -R a-w "$DEST"

# `current` names the install Hearthloom runs
if [ -e "$ROOT_REAL/current" ] && [ ! -L "$ROOT_REAL/current" ]; then
  die "$ROOT_REAL/current exists and isn't a link; move it away and run this again"
fi
ln -sfn "agy-$VERSION" "$ROOT_REAL/current"

echo
echo "Installed: $ROOT_REAL/current -> agy-$VERSION"
echo "If you have never signed in to Antigravity on this Mac, do it once in your own terminal:"
echo "  AGY_CLI_DISABLE_AUTO_UPDATE=true $ROOT_REAL/current/agy"
