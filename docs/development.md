# Development

## Build and check

```
just check      # cargo check --workspace --all-targets
just test       # cargo test --workspace
just clippy     # cargo clippy --workspace --all-targets -- -D warnings
just fmt        # cargo fmt --all
```

Every change passes `cargo fmt --check`, `clippy -D warnings` and the tests.

## Writing a crate

- Shape and rules: [architecture.md](architecture.md#declarations).
- Manifest template: `crates/lib/au-core/manifest-example.toml`.
- Tests call `run` with `au_core::TestCtx`, which records progress, logs, settings and emitted results.
- Shared code goes in a library crate in `crates/lib/`.

## Crate map

The planned crates are in [tiers.md](tiers.md). To see them as a map:

```
python3 tools/crate-map/gen.py docs/tiers.md tools/crate-map/template.html crate-map.html
```

## Benchmarks

- Before running any benchmark, follow [benchmarks/README.md](../benchmarks/README.md).

## Git

- Commit after every small change, with a clear message. Never batch changes.
- **Push to `origin` after every commit.** Pull with rebase first; if a push is rejected, rebase and push again.
- Keep branches short-lived: merge to `main` quickly, then delete the branch.
