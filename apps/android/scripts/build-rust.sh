#!/usr/bin/env bash
# Builds the UniFFI library for arm64-v8a and generates the Kotlin bindings into apps/android/app/src/main.
# Needs: ANDROID_NDK_HOME (NDK r27), rustup target aarch64-linux-android, cargo-ndk (for the env only),
# LIBCLANG_PATH (a libclang.dll dir; rquickjs-sys generates bindings for this target, see docs/decisions.md).
# Usage: build-rust.sh [release|debug]
set -euo pipefail
PROFILE="${1:-release}"
ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
cd "$ROOT"
: "${ANDROID_NDK_HOME:?set ANDROID_NDK_HOME}"
eval "$(cargo ndk-env -t arm64-v8a 2>/dev/null)"
HOST_TAG="windows-x86_64"; [ -d "$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/$HOST_TAG" ] || HOST_TAG="linux-x86_64"
TC="$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/$HOST_TAG"
CLANG_VER="$(ls "$TC/lib/clang" | head -1)"
export BINDGEN_EXTRA_CLANG_ARGS_aarch64_linux_android="$BINDGEN_EXTRA_CLANG_ARGS_aarch64_linux_android -isystem $TC/lib/clang/$CLANG_VER/include"
EXT=""; [ "$HOST_TAG" = "windows-x86_64" ] && EXT=".cmd"
# cargo-ndk-env points the linker at its own shim, which only works under `cargo ndk`: use NDK clang directly.
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$TC/bin/aarch64-linux-android24-clang$EXT"
# 16 KB page-size devices (Android 15+): NDK r27 still links with 4 KB alignment by default.
FLAG=(-C link-arg=-Wl,-z,max-page-size=16384)
# Compilers write source paths into the library; without this it names the home folder of whoever built it.
W() { command -v cygpath >/dev/null && cygpath -w "$1" || echo "$1"; }
FLAG+=("--remap-path-prefix=$(W "$ROOT")=/music" "--remap-path-prefix=$(W "$HOME/.cargo")=/cargo" "--remap-path-prefix=$(W "$HOME/.rustup")=/rustup")
CARGO_ENCODED_RUSTFLAGS="$(IFS=$'\x1f'; echo "${FLAG[*]}")"; export CARGO_ENCODED_RUSTFLAGS
# The same for the bundled C code (QuickJS, SQLite). Cargo does not see the change, hence the clean.
export CC_SHELL_ESCAPED_FLAGS=1
MAP="'-ffile-prefix-map=$(W "$ROOT")=/music' '-ffile-prefix-map=$(W "$HOME/.cargo")=/cargo'"
export CFLAGS_aarch64_linux_android="${CFLAGS_aarch64_linux_android:-} $MAP"
cargo clean -q --release --target aarch64-linux-android -p rquickjs-sys -p libsqlite3-sys
FLAGS=(--target aarch64-linux-android -p music-android-ffi)
[ "$PROFILE" = "release" ] && FLAGS+=(--release)
cargo build "${FLAGS[@]}"
SO="$ROOT/target/aarch64-linux-android/$PROFILE/libmusic_android.so"
JNI="$ROOT/apps/android/app/src/main/jniLibs/arm64-v8a"
mkdir -p "$JNI"
cp "$SO" "$JNI/libmusic_android.so"
# Kotlin bindings: library mode needs the UniFFI metadata symbols, which the stripped release .so lacks,
# so read them from an unstripped host build of the same crate (the interface is target-independent).
unset CARGO_ENCODED_RUSTFLAGS
env -u CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER cargo build -q -p music-android-ffi --features cli
HOSTLIB="$(ls "$ROOT"/target/debug/music_android.dll "$ROOT"/target/debug/libmusic_android.so 2>/dev/null | head -1 || true)"
GEN="$ROOT/apps/android/app/build/generated/uniffi/kotlin"
rm -rf "$GEN"; mkdir -p "$GEN"
cargo run -q -p music-android-ffi --features cli --bin uniffi-bindgen -- generate --library "$HOSTLIB" --language kotlin --out-dir "$GEN" --no-format
echo "OK: $(du -h "$JNI/libmusic_android.so" | cut -f1) $JNI/libmusic_android.so; bindings in $GEN"
