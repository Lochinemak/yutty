# Yutty

An Android SSH client that shares an encrypted vault with the desktop app
Netcatty. Native Kotlin + Jetpack Compose UI, a Rust core reached through
UniFFI, and ConnectBot's termlib (libvterm) for the terminal.

Yutty is an independent implementation. It talks to Netcatty only through
the sync file format, which is specified in [`docs/protocol/`](docs/protocol/README.md).
Netcatty's code is never copied. A local Netcatty checkout is used at
development time only, as a test oracle.

## Layout

| Path | What |
| --- | --- |
| `app/` | Compose UI, sessions, foreground service, Keystore-wrapped vault key |
| `core/` | UniFFI Kotlin bindings plus the Rust `.so` files (built by Gradle) |
| `benchmark/` | Macrobenchmarks and the Baseline Profile generator |
| `rust/crates/yutty-ssh` | russh client: connect, auth, known hosts, shell |
| `rust/crates/yutty-vault` | Pure logic: sync envelope, CRDT (schema 2), sync decisions, host view, connection resolution, local replica format |
| `rust/crates/yutty-ffi` | The UniFFI surface Kotlin sees |
| `rust/crates/yutty-vault-cli` | Dev tool used by the conformance tests |
| `rust/crates/yutty-devserver` | Fake SSH server for trying the app in the emulator |
| `conformance/` | Differential tests against the desktop's own sync code |
| `docs/protocol/` | Behavioural spec of the sync file and of connection resolution |

## Build and test

```bash
scripts/doctor.sh                       # checks SDK, NDK, JDK, Rust targets
./gradlew :app:installDebug             # builds the Rust core for arm64-v8a + x86_64 too
cd rust && cargo test --workspace
cd rust && cargo clippy --workspace --all-targets -- -D warnings
```

Use Android Studio's JBR as `JAVA_HOME`.

Conformance against the desktop (needs a Netcatty checkout with
`node_modules` installed):

```bash
cd conformance && NETCATTY_DIR=/path/to/Netcatty npm test
YUTTY_CONFORMANCE_CASES=3000 NETCATTY_DIR=/path/to/Netcatty npm test   # larger random sample
```

Trying the terminal without a real server: run
`rust/target/debug/yutty-devserver 2222 [authorized_keys]` and add a host
`10.0.2.2:2222` in the emulator. The dev server's test account is printed on
start-up; keys listed in the optional `authorized_keys` file can sign in as
that user too (push the private key to `/sdcard/Download` to import it).

Performance work is measured on the `profiling` build type (release code,
debug-signed, profileable). For Macrobenchmarks and the Baseline Profile:

```bash
./gradlew :app:generateBaselineProfile
./gradlew :benchmark:connectedBenchmarkReleaseAndroidTest
```
