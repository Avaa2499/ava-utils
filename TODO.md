# TODO

Honest triage from a full read-only review (2026-12). Ordered by priority: P0 = fix first,
P4 = only if it stops being annoying. Suggested rule for this phase: **finish and converge,
don't expand.** No new crates until P0–P2 are done.

## Where things stand (2026-12-05)

- 51 crates are built and wired into the program; all 881 tests pass. The GUI (`au gui`) has
  steps 1–4 of [docs/gui.md](docs/gui.md) done.
- The Codex queue is stopped and stays stopped until P0–P2 are done. 34 crates are left in
  `.claude/agents-kit/queue.txt`; nothing is half-built.
- Housekeeping is done. The project docs are rewritten; the crate READMEs are next.
- Every open item below was re-checked against the code today and is still true.

## P0 — Correctness and safety

1. **GUI approval path.** `crates/app/ava-utils/src/main.rs` (`GuiBackend::run`) passes
   `&mut |_| true` for approval, relying on the GUI having asked first. Make the yes a
   structural guarantee, not a convention: either pass the real approval callback through, or
   have `visitor::run` refuse `over_yes` claims from non-interactive callers.
2. **`file-mover delete` guard only covers the terminal path.** The
   `!io::stdin().is_terminal()` check lives in `visit()` in `main.rs`; the GUI path bypasses
   it. Move the "destructive command needs a human present" rule into `visitor::run` (or into
   the crate itself) so every front end inherits it.
3. **Silent drop of pending emitted results** (`crates/lib/au-core/src/link.rs`,
   `PENDING_LIMIT`). When >1000 results wait for "done", the oldest are dropped with only a
   red log line. At minimum, surface it to the visitor as a warning; better, apply backpressure
   (stop accepting new emits) instead of losing data.
4. **GUI arg splitter quoting** (`crates/app/gui/src/args.rs`). Backslash inside double quotes
   is treated as an escape; real shells keep it literal there. Either match shell semantics or
   document the subset.
5. **`file-mover` conflict loop** (`src/jobs.rs`, `target()`): `for index in 0u64..` has no
   bound. In practice it terminates, but add a sane cap with a clear error.
6. **Fix the flaky test** `the_fifth_crash_in_ten_minutes_is_not_restarted`
   (`crates/app/ava-utils/tests/crash.rs:121`). Flaky tests erode trust in the whole suite.
   Also: the tests' `Home::drop` kills crates through their PID file, and fails silently if
   that file is empty or stale, leaving a test crate running. Seen again on 2026-12-05: a
   `__serve mail-parser` left behind by a workspace test run.
7. **Verify syncer against the real Syncthing REST API** (openquestions 4.10) — it was written
   from memory. Either verify with a live Syncthing or mark the crate experimental in its
   manifest/README.
8. **Decide the sha2 story**: `hasher` and `todo-list` use different `sha2` majors (0.11 vs
   0.10). Today: 0.11 in `hasher` and `attachment-saver`; 0.10 in `todo-list`, `encrypter`,
   `camera-capture` and `crash-reporter`; `downloader` uses `ring`. Unify (workspace dependency), and
   do the planned `ring` → pure-Rust swap if decided (openquestions 4.5).
9. **GUI: a status error shows as "Stopped".** `refresh_status` in `crates/app/gui/src/lib.rs`
   uses `.unwrap_or(Status::Stopped)`, so a lock-file error looks like a stopped crate. Show
   it as an error instead.
10. **GUI: a panic in a job thread can take the window down.** The job display uses
    `.expect("job lock")`; if the job thread panics while holding that lock, the lock is
    poisoned and the window panics too. Recover the lock (`into_inner`) or catch the panic in
    the job thread.

## P1 — Docs that lie or contradict themselves

**The docs rewrite (decided 2026-12-05):** rewrite the project docs (README, docs/*, openquestions) and the 51 built crates' READMEs, one doc at a time
with Ava. Goal: every claim matches the code, and the docs are restructured (one place per
topic, shorter files); rules keep their meaning. **Project docs done 2026-12-05:** the rules
moved from architecture.md to rules.md; architecture.md says per section what is built today;
crates.md is generated from crate-list.md. Left: the 51 built crates' READMEs.

11. **Done 2026-12-05.** README rewritten: no false claims, quick start that runs the program, next steps, every doc linked.
12. **Resolve the docs' self-contradictions** (openquestions 1.1–1.5). The rules moved to
    `docs/rules.md`; each contradiction is now marked "undecided" where it appears, with a link to
    its question. Still needs Ava's answers, then the answers go into the docs.
13. **Done 2026-12-05.** The crate list is now `docs/crate-list.md` (edited by hand), and
    `docs/crates.md` is generated from it by `just crates` (tier-check `--write`). A tier-check
    test fails if crates.md is out of date. Generating from the manifests instead is still open:
    only built crates have one.
14. **Done 2026-12-05.** architecture.md now says the install check is not built yet (each section ends with what is
    built today). Building the check is still worth doing; it is item 26's drift guard.
15. **Done 2026-12-05.** roadmap.md rewritten: built, not built yet (37 crates, the runtime pieces, the GUI's step 5),
    later. The order to work in lives here in TODO.md.
16. **Done 2026-12-05.** Delete or commit `audit.md`: its findings not already here became items 6 (test cleanup), 9 and 10; the file is deleted.

## P2 — Housekeeping (an afternoon)

17. **Done 2026-12-05.** Prune the `.claude/` graveyard: the 15 `agent-*` worktrees, `codex-camera-capture` (merged) and `merge-station` are removed with their branches; worktrees pruned. The Codex merge script already removes a crate's worktree after merging it. Also deleted the Slint/fenestra test apps. `.claude/` went from ~62 GB to 6 MB.
18. **Done 2026-12-05.** Delete the 8 core dumps: the 8 ava-utils dumps from 2026-12-03 are deleted. Other programs' dumps were left alone.
19. **Done 2026-12-05.** `.gitignore`: `.claude/worktrees/` and `.claude/agents-kit/` are ignored in `.gitignore` (agents-kit was only in the local `.git/info/exclude`); `tools/tier-check/target` is ignored by `target`.
20. **Done 2026-12-05.** Example `config.toml` in docs/configuration.md, with the real keys (`size_limit`, `disk_size`,
    crate sections, `[gui]`) and which general settings are built.
21. **Done 2026-12-05.** Repo hygiene: `git status` is clean. CHANGELOG.md and CONTRIBUTING.md are
    deleted (no releases; `git log` is the history); the git rules moved to `docs/development.md`.
    `tiers.md` became `docs/crate-list.md` + the generated `docs/crates.md` (item 13).

## P3 — Scope: freeze and converge

22. **Freeze tiers.md ambition.** Don't build tier 1+ crates beyond what's planned near-term.
    Mark the roadmap "Now" list as the only active scope.
23. **Archive README-only crate folders** (`crates/money/`, the placeholder READMEs in
    `media/`, `images/`, `text/`, `planning/`) into a `plans/` folder or a branch, so the tree
    only contains code that exists. READMEs for unbuilt crates are a to-do list wearing a
    crate's clothes. 37 folders today. The Codex scripts (`run-codex.sh`, `prep-codex.sh` in
    `.claude/agents-kit/`) look for a crate's spec in `crates/*/<name>/`, so update them in the
    same change.
24. **Answer openquestions.md in one sitting.** It's the project's biggest drag: 48 decisions
    all waiting. Batch-answer with your partner, move answers into docs, delete the file's
    resolved entries. Target: empty.
25. **Defer (explicitly, in roadmap.md):** flows, MCP server,_device pairing, GUI polish
    beyond current state, `au log`, tab completion. Write down "not now" so they stop
    re-growing in your head.

## P4 — Nice to have, only after P0–P3

26. Reduce adapter boilerplate: 52 near-identical `*_adapter.rs` files could be macro- or
    codegen-generated from `manifest.toml` (which also helps item 14).
27. `PROCESS_LISTER`/``static`` ordering in `main.rs` is arbitrary; sort `CRATES` alphabetically
    and generate it from the same source as the adapters.
28. Consider workspace-level lints (`cargo misc-lints` or clippy config in Cargo.toml) so
    GUI-style `.expect()`/`unwrap_or_default` swallow patterns get caught in review.

## Suggested order of attack

1. ~~P2 housekeeping first~~ Done 2026-12-05.
2. P1 docs rewrite, step by step with Ava (started 2026-12-05).
3. P0 items 1–2 (safety), then the rest of P0.
4. P3 decision meeting, then silence: back to building only what "Now" says.