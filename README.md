# ava-utils

A toolbox of small modular Rust crates. Each crate has one bounded scope, and works like a black box: data goes in, other data comes out. Durable and reliable first.

All crates are built into one program, `ava-utils` (`au` for short, when `just install` finds that name free). Each runs in its own process and talks to the others over local sockets. Today only permanent delete commands wait for your yes. Other commands run at once. Later, results will also move along flows you define.

## Quick start

```
just test
cargo build --release -p ava-utils
target/release/ava-utils notes create shopping "eggs, milk"
target/release/ava-utils gui
```

The program keeps its settings and every crate's data next to itself; see [Configuration](docs/configuration.md) before real use.

## Next steps

1. [TODO.md](TODO.md): what to work on now, in order. Add no new features or content until P0–P2 are done. A change that a bug or stability needs is a bugfix, not a feature.
2. [Rules](docs/rules.md) and [Architecture](docs/architecture.md): read both before changing anything.

## Docs

- [Rules](docs/rules.md): The rules everything is built on.
- [Architecture](docs/architecture.md): How it runs, and what of it is built today.
- [Configuration](docs/configuration.md): The install folder, `config.toml` and every setting's default.
- [Development](docs/development.md): Building, testing, writing a crate, benchmarks.
- [GUI](docs/gui.md): The window, what it does and what is still to come.
- [Design decisions](docs/design-decisions.md): What decisions were made, and why.
- [Roadmap](docs/roadmap.md): What's built and what's planned.
- [Open questions](openquestions.md): Every decision still waiting on Ava.
- [Crates](docs/crates.md): Each crate's name, description, and dependencies.

## Licence

Free for personal and noncommercial use under the PolyForm Noncommercial License 1.0.0 (see [LICENSE](LICENSE)). Business use needs a commercial licence, so contact me via [butterflytech.uk](https://butterflytech.uk). For contributions, see [CONTRIBUTING.md](CONTRIBUTING.md).
