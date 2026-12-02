# ava-utils

A toolbox of small Rust crates. Each crate does one job: data goes in, other data comes out. Durable and reliable first.

## Crates

- One job per crate. A crate is a black box, known only by what it takes and what it gives.
- A crate takes what it is handed. It never fetches its own input.
- A crate owns its own data and never holds another crate's.
- A crate's input comes from the user or another crate. Its output goes to the user or another crate.
- Never two crates doing the same job. A crate fed a different input is still the same crate.
- The full list of planned crates is in [tiers.md](tiers.md).

## Tiers

- Tier 0 crates need nothing but the user or the machine.
- Every other crate's tier is one below the deepest crate it uses. Arrows only point down.
- This makes circles impossible. Install checks it and refuses a crate whose tier is wrong.

## Circles

No circles by default. When one appears, fix it in this order:

1. A crate holds another crate's data: move the data to its owner.
2. A crate fetches its own input: make it take the input instead.
3. Two crates are really one job: merge them.

If none of these work, the loop is real feedback (the crate learns from its own results). Then it is allowed as a **feedback arrow**:

- declared, so every loop is visible
- one-way, never waits for an answer
- fires only when the value changed

Every circle must contain a feedback arrow. Install refuses an unmarked circle.

## Records

- What happened (plays, skips, searches) is kept as records.
- Each record type has one owner crate, which keeps it in its own file. Only the owner writes; anyone reads.
- Writing a record never triggers anything. A crate reads records when it starts. Feedback is therefore always a loop across time, never a spiral.
- Sources never read where crates write, and a crate ignores its own output.

## Open

- **Wiring:** what hands one crate's output to the next, other than the user.
- How crates run and talk (process per crate, sockets, or something else).

## Git

- Commit after every small change, with a clear message. Never batch changes.
- **Push to `origin` after every commit.** Pull with rebase first; if a push is rejected, rebase and push again.
- Keep branches short-lived: merge to `main` quickly, then delete the branch.
