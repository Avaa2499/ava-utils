# GUI plan

The plan for the GUI. Look, layout and framework are settled in [design-decisions.md](design-decisions.md): Ava's website palettes and font, Unsloth Studio's layout, Slint. The prototype that won the blind test is `.claude/agents-kit/gui-test/b` (untracked); the real crate starts from it.

The rule from [architecture.md](architecture.md): the GUI is only a front end for `au`. Each button saves typing a command. Closing it never stops crates. When it opens, it starts every crate except disabled ones.

## Choices this plan assumes

Each is in [openquestions.md](../openquestions.md) section 7. If Ava picks differently, only the step named changes.

1. **Built into the one program, as `au gui`.** Every crate is built into one program file, so the GUI is too. Cost: Slint adds to the program's size (the prototype was 23 MB stripped on its own). Step 2.
2. **A visitor, like `au`, not a crate with a tier.** It uses every crate, so as a crate it would sit above all tiers and its manifest would list all of them. As a visitor it says hello as "gui", sends jobs and waits for "done", exactly like `au`. Step 1.
3. **Theme settings go in a `[gui]` section of `config.toml`,** written only by the GUI. Step 3.
4. **A command's arguments are typed into one text box** in the first version, with the command's usage line as the hint (e.g. `get <url>`). Separate fields per argument need every manifest to describe its arguments, which is a later change. Step 3.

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
- On open, it starts every crate that isn't disabled.
- Fonts: the full Atkinson Hyperlegible Next (OFL), bundled. The prototype used the website's Latin-only subset.

### 3. Running commands: done

- Pick a command, type its arguments and press Run. Permanent delete commands open "Run this?" with the crate, command and arguments. Yes sends the job. No sends nothing. Changing the crate, command or page closes the box. Other commands run at once.
- The job card shows "still working" and how long it has been running. The runtime's "still working" carries no percentage, so a progress bar with a real percentage needs a protocol change. That is not part of this plan.
- Results show as formatted JSON; errors in red. Over-time results (file-watcher, clock) appear as they arrive, until stopped.
- Theme choices are saved to `config.toml` `[gui]` and read on start.
- A job can be stopped: the window closes its connection, and the crate logs that nobody was waiting.
- Favourites are saved there too.

### 4. Logs: done

- Reads each crate's `logs/` files directly (plain files, anyone may read).
- All crates merged by time, filters by level (yellow, orange, red) and by crate, following new lines live.
- Does not wait for `au log`; both read the same files.
- Shows the newest 5 000 lines, newest first, from the end of each crate's current log piece. Older pieces are not read; `au log` will cover the full history.

### 5. Waiting on the runtime

These screens stay out until the runtime has what they show:

- **Approvals:** needs flows and a decision about the yes for flow runs (openquestions.md section 3, question 1).
- **Flows:** the drag-and-drop flowchart needs flow files.
- **Enable / Disable buttons:** need `au enable` and `au disable`.

## Testing

- Slint's testing backend drives the UI without a window: click, type, read text.
- Screenshots through the software renderer, as the prototype did, so the look can be checked without a display.
- Tests never touch real crates' data: they use a temporary install folder, like `tests/wired.rs`.

## Building

- Slint finds system fonts through fontconfig (via parley/fontique). Enable fontique's `fontconfig-dlopen` feature so fontconfig is loaded when the program starts instead of linked at build time: then building needs no `fontconfig-devel`, and the program still runs on any desktop Linux, which always has fontconfig. Checked on the prototype.
- Weak machines: `SLINT_BACKEND=winit-software` draws with the CPU only. A setting can make that the default later.
