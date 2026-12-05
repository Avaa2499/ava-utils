check:
    cargo check --workspace --all-targets

test:
    cargo test --workspace
    cargo test --manifest-path tools/tier-check/Cargo.toml

# Check the tier rules in docs/crate-list.md and regenerate docs/crates.md from it.
crates:
    cargo run -q --release --manifest-path tools/tier-check/Cargo.toml -- docs/crate-list.md --write docs/crates.md

clippy:
    cargo clippy --workspace --all-targets -- -D warnings

fmt:
    cargo fmt --all

install:
    cargo build --release -p ava-utils-cli
    install -Dm755 target/release/au "$HOME/.local/bin/au"
    mkdir -p "$HOME/.local/share/bash-completion/completions"
    "$HOME/.local/bin/au" completions bash > "$HOME/.local/share/bash-completion/completions/au"
