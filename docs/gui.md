# GUI plan

The plan for the GUI. Look, layout and framework are settled in [design-decisions.md](design-decisions.md): Ava's website palettes and font, Unsloth Studio's layout, Slint.

The rule from [architecture.md](architecture.md): the GUI is only a front end for `au`. Each button saves typing a command. Closing it never stops crates. Today it starts every crate when it opens. The plan is for it to skip crates that are disabled or stopped by hand. A crate stopped by hand stays stopped until a job needs it.

## GUI choices

- The GUI is built into the same program. Run it with `au gui`. It is a visitor outside the tiers. It says hello as "gui", sends jobs and waits for "done".
- Only the GUI writes its theme settings in `[gui]` in `config.toml`.
- Arguments go in one text box. The command's usage is the hint. Separate fields are planned once manifests describe their arguments.

## Steps

### 1. Share the visitor code: done

- Move `visit` and `send` out of `crates/app/ava-utils/src/main.rs` into a module both `au` and the GUI call.
- For permanent commands, the terminal asks `Run? [y/N]` and the GUI shows "Run this?". The visitor requires a yes before it sends the job.
- Results, "still working" warnings and over-time results come back through callbacks instead of `println!`.
- Add a status check: running means the crate's alive lock is held. Read only, so it can't start anything.
- Tests: the existing end-to-end tests still pass; new ones cover a refused yes (nothing sent) and the status check.

### 2. The window: done

- A library crate `crates/app/gui` with the Slint UI, started by `ava-utils gui` (`au gui` once the name `au` exists).
- From the prototype: sidebar with ☰, categories, Favourites, the crate list, details on the right, Settings sliding in with themes and Light/Dark.
- An About page in the sidebar, under Crates and Logs: "Made in Rust", links to the repository and butterflytech.uk, and the Slint badge (AboutSlint). It has its own page because the Slint Royalty-free License 2.0 asks for the badge on an About screen reachable from the top-level menu. Settings has a button that opens it.
- Real data: the crate list, groups, descriptions and commands come from the manifests built into the program. Status comes from step 1's check, refreshed every 2 seconds.
- On open, it starts every crate.
- Fonts: the full Atkinson Hyperlegible Next (OFL), bundled. The prototype used the website's Latin-only subset.

### 3. Running commands: done

- Pick a command, type its arguments and press Run. Permanent delete commands open "Run this?" with the crate, command and arguments. Yes sends the job. No sends nothing. Changing the crate, command or page closes the box. Other commands run at once.
- The job card shows "still working" and how long it has been running. The runtime's "still working" carries no percentage, so a progress bar with a real percentage needs a protocol change. That is not part of this plan.
- Results show as formatted JSON; errors in red. Over-time results (file-watcher, clock) appear as they arrive, until stopped.
- Theme choices are saved to `config.toml` `[gui]` and read on start.
- A job can be stopped: the window closes its connection, and the crate logs that nobody was waiting.
- Favourites are saved there too.

### 4. Logs: done

- Reads each crate's `logs/` files directly. Shows local times with milliseconds when the line includes them.
- All crates merged by time, filters by level (yellow, orange, red) and by crate, following new lines live.
- Does not wait for `au log`; both read the same files.
- Shows the newest 5 000 lines, newest first, from the end of each crate's current log piece. Older pieces are not read; `au log` will cover the full history.

### 5. Waiting on the runtime

These screens stay out until the runtime has what they show:

- **Approvals:** needs flows and [flow approval](rules.md#trust).
- **Flows:** the drag-and-drop flowchart needs flow files.
- **Enable / Disable buttons:** need `au enable` and `au disable`.

## Testing

- Slint's testing backend drives the UI without a window: click, type, read text.
- Screenshots through the software renderer, as the prototype did, so the look can be checked without a display.
- Tests never touch real crates' data: they use a temporary install folder, like `tests/wired.rs`.

## Building

- Slint finds system fonts through fontconfig (via parley/fontique). Enable fontique's `fontconfig-dlopen` feature so fontconfig is loaded when the program starts instead of linked at build time: then building needs no `fontconfig-devel`, and the program still runs on any desktop Linux, which always has fontconfig. Checked on the prototype.
- Weak machines: `SLINT_BACKEND=winit-software` draws with the CPU only. A setting can make that the default later.
