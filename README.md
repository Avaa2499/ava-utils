# ava-utils

A toolbox of small modular Rust crates. Each crate does one job: data goes in, other data comes out. Durable and reliable first.

All crates are built into one program, `ava-utils` (`au` for short). Each runs in its own process and talks to the others over local sockets. Results only move along flows you define, and for now every action waits for your yes.

## Quick start

```
just test
```

The runtime that lets `au` start and talk to crates is not built yet; see the [roadmap](docs/roadmap.md).

## Docs

- [Architecture](docs/architecture.md): the rules everything is built on. The source of truth.
- [Configuration](docs/configuration.md): the install folder, `config.toml` and every setting's default.
- [Development](docs/development.md): building, testing, writing a crate, benchmarks.
- [Design decisions](docs/design-decisions.md): why the bigger choices were made.
- [Roadmap](docs/roadmap.md): what's being built now and what's next.
- [Open questions](openquestions.md): every decision still waiting on Ava.
- [tiers.md](tiers.md): every planned crate, what it takes and gives.
- [Contributing](CONTRIBUTING.md) · [Changelog](CHANGELOG.md) · [License](LICENSE)
