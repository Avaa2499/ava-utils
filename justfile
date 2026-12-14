check:
    cargo check --workspace --all-targets
    cargo check --manifest-path tools/tier-check/Cargo.toml --all-targets

test:
    cargo test --workspace
    cargo test --manifest-path tools/tier-check/Cargo.toml

# Check the tier rules in docs/crate-list.md and regenerate docs/crates.md from it.
crates:
    cargo run -q --release --manifest-path tools/tier-check/Cargo.toml -- docs/crate-list.md --write docs/crates.md

crate-map:
    cargo run -q --manifest-path tools/tier-check/Cargo.toml --bin crate-map -- generate docs/crate-list.md tools/crate-map/template.html crate-map.html

crate-map-check:
    cargo run -q --manifest-path tools/tier-check/Cargo.toml --bin crate-map -- check docs/crate-list.md tools/crate-map/template.html crate-map.html

clippy:
    cargo clippy --workspace --all-targets -- -D warnings
    cargo clippy --manifest-path tools/tier-check/Cargo.toml --all-targets -- -D warnings

fmt:
    cargo fmt --all
    cargo fmt --all --manifest-path tools/tier-check/Cargo.toml

# Install the program into `dir` (its settings and data live there too) and put `ava-utils`
# and `au` on PATH in `bin`, both pointing at it. `au` is skipped if something else has that name.
install dir=(home_directory() / ".local/share/ava-utils") bin=(home_directory() / ".local/bin"):
    #!/usr/bin/env bash
    set -euo pipefail
    cargo build --release -p ava-utils
    mkdir -p "{{dir}}" "{{bin}}"
    # Replace by rename, so crates still running from the old file keep working.
    install -m755 target/release/ava-utils "{{dir}}/.ava-utils.new"
    mv -f "{{dir}}/.ava-utils.new" "{{dir}}/ava-utils"
    ln -sfn "{{dir}}/ava-utils" "{{bin}}/ava-utils"
    echo "installed: {{dir}}/ava-utils, linked as {{bin}}/ava-utils"
    if [ "$(readlink "{{bin}}/au" || true)" = "{{dir}}/ava-utils" ]; then
        echo "au: already linked"
    elif [ -e "{{bin}}/au" ] || [ -L "{{bin}}/au" ] || command -v au >/dev/null; then
        echo "au is already taken by $(command -v au || echo "{{bin}}/au"); use ava-utils" >&2
    else
        ln -s "{{dir}}/ava-utils" "{{bin}}/au"
        echo "au: linked as {{bin}}/au"
    fi
