# Changelog

## Unreleased

- Docs split into README.md and `docs/` (architecture, configuration, development, design decisions, roadmap).
- 15 crates moved to the new shape: `Request`, `Response`, `Error`, `run(request, ctx)` and a `manifest.toml` each.
- New library crates: `au-core` (the helper library, with `Ctx` and `TestCtx`) and `cards` (shared .ics/.vcf code for calendar, todo-list and contacts).
- Each crate has its own folder for its data and logs; times are 64-bit milliseconds since the Unix epoch.
- The old systemd-based `ava-utils-*` crates were removed (kept under the tag `old-design`).
