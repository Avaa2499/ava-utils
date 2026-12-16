# Development

The git rules are in [rules.md](rules.md#git).

## Build and check

```
just check      # cargo check --workspace --all-targets
just test       # cargo test --workspace, then tier-check's tests
just clippy     # cargo clippy --workspace --all-targets -- -D warnings
just fmt        # cargo fmt --all
just crates     # check the tier rules and regenerate docs/crates.md
```

Every change passes `cargo fmt --check`, `clippy -D warnings` and the tests.

## Running the program

```
cargo build --release -p ava-utils
target/release/ava-utils <crate> <command> [arguments]
target/release/ava-utils gui
```

The program keeps `config.toml` and every crate's folder next to itself; see [configuration.md](configuration.md). For tests and trying things out, set `AU_HOME` to a scratch folder instead.

## Writing a crate

No new crates, or other new features, until P0–P2 in [TODO.md](../TODO.md) are done. A crate that a bug or stability needs is a bugfix, not a feature.

1. Shape and rules: [architecture.md](architecture.md#declarations) and [rules.md](rules.md#crates).
2. The crate goes in `crates/<group>/<name>/` with its `README.md` (what it does), `manifest.toml` (template: `crates/lib/au-core/manifest-example.toml`) and code, and is added to `members` in the root `Cargo.toml`.
3. Tests call `run` with `au_core::TestCtx`, which records progress, logs, settings and emitted results. Tests never touch real devices, audio, the clipboard, the keyring or the internet.
4. Wire it into the program: an adapter `crates/app/ava-utils/src/<name>_adapter.rs`, an entry in `CRATES` in `crates/app/ava-utils/src/main.rs`, the dependency in `crates/app/ava-utils/Cargo.toml`, and an end-to-end test in `crates/app/ava-utils/tests/wired.rs`.
5. Its line in [crate-list.md](crate-list.md), then `just crates`.

Shared code goes in a library crate in `crates/lib/`.

## Crate map

Every crate is in [crates.md](crates.md), generated from [crate-list.md](crate-list.md). To see them as a map:

```
just crate-map
just crate-map-check
cargo run -q --manifest-path tools/tier-check/Cargo.toml --bin crate-map -- show docs/crate-list.md downloader
```

Open `crate-map.html` in a browser. Use `just crate-map-check` to check whether an existing map is current. Use `show` to list a crate's direct dependencies and users in the terminal.

## Benchmarks

Before running any benchmark, follow [benchmarks/README.md](../benchmarks/README.md).
