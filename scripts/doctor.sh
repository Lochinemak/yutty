#!/usr/bin/env bash
# Checks the local toolchain Yutty needs. Prints one line per check and exits
# non-zero if anything required is missing.
set -uo pipefail
export PATH="$HOME/.cargo/bin:$PATH"
root=$(cd "$(dirname "$0")/.." && pwd)
fail=0
ok()   { printf '  ok    %s\n' "$*"; }
bad()  { printf '  FAIL  %s\n' "$*"; fail=1; }
warn() { printf '  warn  %s\n' "$*"; }

sdk=${ANDROID_HOME:-$HOME/Library/Android/sdk}
[[ -d "$sdk" ]] && ok "Android SDK: $sdk" || bad "Android SDK not found (set ANDROID_HOME)"

want_ndk=$(sed -n 's/^ndk = "\(.*\)"/\1/p' "$root/gradle/libs.versions.toml")
[[ -d "$sdk/ndk/$want_ndk" ]] && ok "NDK $want_ndk" || bad "NDK $want_ndk missing (SDK Manager → NDK side by side)"

java_home=${JAVA_HOME:-"/Applications/Android Studio.app/Contents/jbr/Contents/Home"}
if [[ -x "$java_home/bin/java" ]]; then
  ok "JDK: $("$java_home/bin/java" -version 2>&1 | head -1)"
else
  bad "no JDK at $java_home (set JAVA_HOME)"
fi

if command -v cargo >/dev/null; then
  tc=$(cd "$root/rust" && rustc --version 2>/dev/null) && ok "Rust: $tc" || bad "rust toolchain from rust/rust-toolchain.toml not installed"
  for t in aarch64-linux-android x86_64-linux-android; do
    (cd "$root/rust" && rustup target list --installed 2>/dev/null | grep -qx "$t") && ok "target $t" || bad "rustup target add $t"
  done
else
  bad "cargo not found (install rustup)"
fi

if [[ -n "${NETCATTY_DIR:-}" && -f "$NETCATTY_DIR/domain/convergentSync/index.ts" ]]; then
  [[ -f "$NETCATTY_DIR/node_modules/tsx/dist/esm/index.mjs" ]] && ok "Netcatty oracle: $NETCATTY_DIR" || bad "run npm install in $NETCATTY_DIR"
else
  warn "NETCATTY_DIR unset or wrong: conformance tests will be skipped"
fi

exit $fail
