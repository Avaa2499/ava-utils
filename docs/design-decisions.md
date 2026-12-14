# Design decisions

Why the bigger choices in [rules.md](rules.md) and [architecture.md](architecture.md) were made.

- **Two locks to start a crate (alive and restart), not one.** With one lock, two crates that both see a neighbour die can race to restart it. Two kernel-held locks give one clear winner.
- **Planned crash recovery (3.2 and 3.11).** The sender never sends the same job twice. A crate that crashes mid-job is restarted (1.1). It finishes the job from its own saved copy. See [Messages](architecture.md#messages).
- **Planned alive signal.** Each crate keeps its own signal going from the work itself. Connected neighbours notice and report when it stops. See [Running](architecture.md#running).
- **Idle crates stay running; no sleep mode.** A crate waiting on its socket uses no CPU. Auto-eject (on by default) covers low-power machines by stopping crates unused for 2 hours.
- **Nothing starts on its own.** Crates start only when you run the program; starting at login is a setting, off by default.
- **systemd is optional.** It is only a second source for extra reliability. Everything works the same without it.
- **64-bit only.** No 2038 problem and no 32-bit special cases.
- **Times are milliseconds since the Unix epoch.** One unit everywhere with enough accuracy. 64-bit nanoseconds would only reach the year 2262; seconds plus a second field for fractions means two numbers for every time.
- **Writes go to a temp file, then a rename.** A crash or power cut mid-write never leaves a half-written file: it is always the whole old file or the whole new one.
- **Each crate has its own folder, logs included.** Everything a crate makes belongs to that crate; removing a crate's folder removes all of it.
- **No logs crate.** It would be a single point of failure (no logging when it is down, which is when logs matter most), could not log its own problems, and would turn every log line into a message.
- **Shared code goes in a library crate, not copies.** One copy to fix and test (e.g. `cards` for .ics and .vcf files).
- **Direct commands that need a yes today.** Ava decided on 2026-12-14 that the terminal and GUI ask only for the four permanent delete commands. The visitor waits for a yes before it sends one of these jobs. Other commands run at once.
- **Binary messages are planned.** In the 2026-12-14 test, encoding and decoding a 1 MiB image took about 33 ms as JSON through `serde_json::Value` and about 1 ms as typed postcard. Small jobs took under a microsecond either way. The format is open.
- **Planned feedback.** Ava chose to push it as soon as the value changes. Records are still read when a crate runs.
- **Answers don't depend on earlier callers.** A sensor reads fresh each time, so the same question always means the same thing.
- **`au` is a visitor, not a crate.** It sends a command, waits for "done", prints the reply and exits, like the user.
- **The relay crate is always off unless the user turns it on.** Never the AI or a flow.
- **The GUI uses the colour scheme of Ava's website.** The six palettes from the website's `src/themes/palettes.ts` (Tidepool, Fjord, Hearth, Marmalade, Plum & Brass, Midnight Emerald), each in light and dark, with Atkinson Hyperlegible as the font. Ava already refined them there, so the GUI matches instead of starting over.
- **The GUI's layout follows Unsloth Studio's.** A sidebar that slides out (☰ at its top): Crates, Approvals, Flows, Logs, About, then Favourites, All crates and each category. ⚙ at its bottom slides Settings in from the right. The Crates page has the crate list in the middle and the chosen crate's details on the right: its running job with a progress bar, its commands and what it takes and gives. Prototype: https://claude.ai/artifact/QDCkp6rq7mD6MQTj1fG1un
- **The GUI is built with Slint.** No webview: Ava ruled out anything that is a browser in disguise. Slint is stable (1.x), can match the website's look, runs on Android later, and can draw with the CPU alone on a machine with no usable GPU. In a blind test against fenestra (same screen, same data, Ava couldn't tell them apart by look or feel), Slint used about 59 MB of memory against 92 MB, and 1% of a core against 21% while a progress bar animated. ava-utils is PolyForm Noncommercial, which Slint's GPL option doesn't fit, so it uses Slint's royalty-free licence. That licence needs a visible Slint credit, so the GUI's Settings has an About section with Slint's own About widget, "made in Rust", and links to the repository and butterflytech.uk.
- **The crate list is edited by hand; crates.md is generated from it.** [crate-list.md](crate-list.md) keeps one line per crate, which is quick to edit and easy for tier-check to read. [crates.md](crates.md) is the readable version, with "Depended on by" worked out so it can't disagree with "Depends on". A test fails if crates.md is out of date. Generating from the manifests would be better, but only built crates have one.
