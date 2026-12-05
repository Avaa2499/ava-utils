# tier-check

Reads `docs/crate-list.md` and refuses it if a tier rule from the repo README is broken. Standard library only.

## What it checks

1. Every crate's tier is 0 if it uses nothing, else 1 + the highest tier among the crates it uses (`←`). The used crates' tiers are the ones written in the file.
2. Every name after `←` is a crate listed in the file.
3. No crate is listed twice.
4. No circles among `←` uses. Each circle is printed with the crates in it.
5. Every feedback-arrow target (the name after `⇢` in `## Feedback arrows`) is a listed crate. Feedback arrows don't count towards tiers.

Crate lines are `- **name**: description ← used-1, used-2` under a `## Tier N` heading.

## Run

From this folder:

```
cargo run --release -- ../../docs/crate-list.md
```

Each failure prints one `FAIL:` line naming the crate and the problem, and the exit code is 1. If all is well it prints `OK: N crates, tiers 0-M` and exits 0. Exit code 2 means the file could not be read.

`cargo test` runs a test per check and one on the repo's real crate list, and one that `docs/crates.md` is up to date.
