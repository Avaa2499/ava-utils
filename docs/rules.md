# Rules

The rules everything is built on. How the program carries them out is in [architecture.md](architecture.md); why the bigger ones were chosen is in [design-decisions.md](design-decisions.md).

## Crates

- One job per crate. A crate is a black box, known only by what it takes and what it gives.
- A crate's answer depends only on what it is asked and how things are right now, never on who asked before. A sensor takes a fresh reading each time it is asked.
- Each piece of data has one owner: the crate that creates it. Other crates may read it, never keep their own copy.
- A crate's input comes from the user or another crate. Its output goes to the user or another crate.
- Never two crates doing the same job. A crate fed a different input is still the same crate.
- Keep crates small, but if two do mostly the same work, merge them or move the shared part into a library crate.
- Library crates are shared code, not tools. They live in `crates/lib/` and have no manifest, no socket and no tier. The helper library is the library crate `au-core`.
- Every crate, what it takes and gives, and what it uses: [crates.md](crates.md).

## Tiers

- Tier 0 crates need nothing but the user or the machine.
- Every other crate's tier is one more than the highest tier it uses. Declared feedback arrows are exempt from the tier rule.
- `just crates` checks this on [crate-list.md](crate-list.md) and refuses a crate whose tier is wrong.

## Circles

No circles by default. When one appears, fix it in this order:

1. A crate holds another crate's data: move the data to the crate that creates it.
2. Two crates do mostly the same work: merge them, or move the shared part into a library crate.

If neither works, the loop is real feedback (the crate requires data that depends on its own results). Then it is allowed as a **feedback arrow**:

- explicitly declared, so every loop is visible
- one-way, never waits for an answer
- pushes feedback as soon as the value changes

A circle without a declared feedback arrow is refused. The tier check already excludes declared feedback arrows. Sending feedback is planned.

## Records

- What happened (plays, skips, searches) is kept as records.
- Each record type has one owner crate, which keeps it in its own file. Only the owner writes; anyone reads.
- Writing a record never triggers anything. A crate reads records when it runs.
- Sources never read where crates write, and a crate ignores its own output.

## Trust

- A crate can never pretend to be another crate. Every crate is Ava's own code in one program file, so the name a crate gives in hello is trusted; there is no extra identity check.
- Today the terminal and GUI ask for Ava's yes only for `file-mover delete`, `notes delete`, `contacts delete` and `playback-log delete`. The visitor sends these jobs only after a yes. All other commands run at once.
- At the terminal prompt, enter `y` or `yes`. Case and surrounding whitespace are ignored. End of input declines. Notes and contacts can read a redirected answer. File-mover delete requires terminal input and refuses redirected input before prompting. The GUI gets the answer from its own prompt.
- File-mover also checks the `confirmed` field of a delete request.
- Planned flow approval covers every run. If a flow includes a permanent delete, the approval must show exactly what will be deleted and make sure the user is certain. Where a phone asks is open.
- Planned power actions also require a yes that makes sure the user is certain. Approving a flow counts as the yes for each power action in it. Runs do not ask again. Each power action still shows the 10 second visible warning. See [power-control](../crates/system/power-control/README.md).
- A program running as the same user can send jobs directly to a crate's socket, without a yes.

## Git

- Commit after every small change, with a clear message. Never batch changes.
- **Push to `origin` after every commit.** Pull with rebase first; if a push is rejected, rebase and push again.
- Keep branches short-lived: merge to `main` quickly, then delete the branch.
