#!/usr/bin/env bash
# Creates Yutty's release signing key, once.
#
#   scripts/make-release-key.sh [--repo owner/name] [DIR]
#
# Writes a PKCS#12 keystore and its password into DIR (default
# ~/yutty-signing), outside the repository, readable by you only. With
# --repo it also stores them as GitHub Actions secrets of that repository
# (needs `gh` signed in); nothing is printed but fingerprints.
#
# Every update must be signed with this same key, or Android refuses to
# install it over the old one. Back DIR up offline before deleting it: the
# secrets cannot be read back out of GitHub.
set -euo pipefail

repo=""
if [[ "${1:-}" == "--repo" ]]; then
  repo="${2:?--repo needs owner/name}"
  shift 2
fi
dir="${1:-$HOME/yutty-signing}"
store="$dir/yutty-release.p12"
alias="yutty"

if [[ -e "$store" ]]; then
  echo "A key already exists at $store; refusing to replace it." >&2
  echo "Replacing it would make every installed copy un-updatable." >&2
  exit 1
fi

keytool="${JAVA_HOME:+$JAVA_HOME/bin/}keytool"
command -v "$keytool" >/dev/null || { echo "keytool not found; set JAVA_HOME" >&2; exit 1; }

umask 077
mkdir -p "$dir"
# PKCS#12 uses one password for the store and the key.
openssl rand -base64 33 | tr -d '\n' > "$dir/password.txt"

"$keytool" -genkeypair -v \
  -keystore "$store" -storetype PKCS12 \
  -storepass:file "$dir/password.txt" \
  -alias "$alias" -keyalg RSA -keysize 4096 -validity 36500 \
  -dname "CN=Yutty" >/dev/null 2>&1

echo "Created $store"
echo
"$keytool" -list -v -keystore "$store" -storepass:file "$dir/password.txt" -alias "$alias" \
  | grep -E "SHA1:|SHA256:" | sed 's/^[[:space:]]*/  /'
echo
echo "Register the SHA1 above as a new Android OAuth client (package"
echo "xyz.n631023.yutty) in the Google Cloud project the desktop uses;"
echo "release builds cannot sign in to Google Drive until then."

if [[ -n "$repo" ]]; then
  base64 < "$store" | tr -d '\n' | gh secret set YUTTY_KEYSTORE_BASE64 --repo "$repo"
  gh secret set YUTTY_KEYSTORE_PASSWORD --repo "$repo" < "$dir/password.txt"
  printf %s "$alias" | gh secret set YUTTY_KEY_ALIAS --repo "$repo"
  echo
  echo "Stored YUTTY_KEYSTORE_BASE64, YUTTY_KEYSTORE_PASSWORD and YUTTY_KEY_ALIAS in $repo."
fi
echo
echo "Now back up $dir somewhere offline."
