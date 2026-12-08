#!/usr/bin/env bash
# Builds a Rust crate for one Android ABI with the NDK's clang, without
# cargo-ndk. Gradle's :core module calls this; it also works by hand.
#
#   scripts/cargo-android.sh <abi> <profile> <crate> <out-jni-libs-dir>
#     abi      arm64-v8a | x86_64
#     profile  debug | release
#
# Needs ANDROID_NDK_HOME (Gradle passes the NDK it resolved) or falls back to
# the newest NDK under $ANDROID_HOME / ~/Library/Android/sdk.
set -euo pipefail
export PATH="$HOME/.cargo/bin:$PATH"

abi=$1 profile=$2 crate=$3 out=$4
min_api=${YUTTY_MIN_API:-26}

case "$abi" in
  arm64-v8a) triple=aarch64-linux-android ;;
  x86_64)    triple=x86_64-linux-android ;;
  *) echo "unsupported ABI: $abi" >&2; exit 2 ;;
esac

ndk=${ANDROID_NDK_HOME:-}
if [[ -z "$ndk" ]]; then
  sdk=${ANDROID_HOME:-$HOME/Library/Android/sdk}
  ndk=$(ls -d "$sdk"/ndk/* 2>/dev/null | sort -V | tail -1)
fi
[[ -d "$ndk" ]] || { echo "Android NDK not found; set ANDROID_NDK_HOME" >&2; exit 1; }

case "$(uname -s)" in
  Darwin) host=darwin-x86_64 ;;
  Linux)  host=linux-x86_64 ;;
  *) echo "unsupported host OS" >&2; exit 1 ;;
esac
bin="$ndk/toolchains/llvm/prebuilt/$host/bin"
clang="$bin/${triple}${min_api}-clang"
[[ -x "$clang" ]] || { echo "missing $clang" >&2; exit 1; }

key=${triple//-/_}
KEY=$(echo "$key" | tr '[:lower:]' '[:upper:]')
export "CC_${key}=$clang"
export "CXX_${key}=${clang}++"
export "AR_${key}=$bin/llvm-ar"
export "CARGO_TARGET_${KEY}_LINKER=$clang"
export "CARGO_TARGET_${KEY}_AR=$bin/llvm-ar"
# 16 KB page alignment, required for apps targeting Android 15+ on Play.
export "CARGO_TARGET_${KEY}_RUSTFLAGS=-C link-arg=-Wl,-z,max-page-size=16384"

root=$(cd "$(dirname "$0")/../rust" && pwd)
flags=()
[[ "$profile" == release ]] && flags+=(--release)
(cd "$root" && cargo build -p "$crate" --target "$triple" "${flags[@]}")

lib=$(echo "$crate" | tr - _)
mkdir -p "$out/$abi"
cp "$root/target/$triple/$profile/lib$lib.so" "$out/$abi/"
echo "copied lib$lib.so -> $out/$abi/"
