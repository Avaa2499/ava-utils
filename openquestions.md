# Open questions

Every question still waiting on Ava. Answer in any order; "(Recommended)" marks the suggested option. When one is answered, its answer moves into the right doc and the question is deleted here.

## 1. Conflicts in rules.md and architecture.md (most important)

1. **The visitor restarts crashed crates, but architecture.md says `au` "never restarts crates".** Runtime step 4 made the visitor restart a crate that dies mid-job, because today the visitor is the only thing connected to it. Options:
   - Allow it: the visitor counts as "a crate connected to it" for restarts (Recommended; change the line in architecture.md).
   - Keep the rule: the visitor only reports the crash; nothing restarts until a crate-to-crate link exists.
2. **Feedback arrows vs tiers.** "Arrows only point down" and "this makes circles impossible", yet "every circle must contain a feedback arrow". Does install exempt declared feedback arrows from the tier rule? (Recommended: yes.)
3. **Feedback: push or read?** A feedback arrow "fires only when the value changed" (a push), but "writing a record never triggers anything" (a read on a later run). Which one is it?
4. **Stop vs disable.** `au` can "stop" a crate, but a crate "stops only when disabled, at logout, or by auto-eject", and upgrades also stop crates. Is a manual stop its own action (can be started again by the next job) or the same as disable?

## 2. Runtime defaults picked last night (confirm or change)

1. Socket, lock, pid and crash files live in each crate's folder under `run/`. A socket path over 107 bytes is refused.
2. Messages carry JSON: a job is `{job_id, request}`, a reply is `{"ok": ...}` or `{"error": "..."}`.
3. Log line times are local time, to the second.
4. Ctrl-C on the visitor stops that job only; the crate keeps running.
5. A listener waiting on the outside world gets no yellow/orange/red warnings.
6. `AU_HOME` overrides the install folder, for tests and development only.

## 3. Runtime, not decided yet

1. **The yes on phones and in flows.** Where should a phone ask? Does approving a flow file count as the yes for every run, or does each permanent delete ask again?
2. **Repeat after a crash.** A job that changes something is sent again if the receiver crashes before "done", so it can happen twice. Job IDs stop most repeats; is the rare remaining case acceptable?
3. **Crash cutoff reset.** After 5 crashes in 10 minutes a crate is not restarted. Does time passing or the next job you start by hand clear it?
4. **Does "hello" to a neighbour that isn't running start it?**
5. **`install` and `remove`.** What do they mean now that every crate is in one program file?
6. **Stop signal.** Add a stop signal to `ctx` that a crate can sleep on, so listeners (clock, file-watcher, network-sensor) stop waking every 100 ms to 1 s to check `stopping()`. (Recommended: yes.)
7. **`max_job_time` vs the 31 s red.** A job with no progress output: red at 31 s, or only after its declared `max_job_time`?
8. **Flows: who opens the connection.** In a flow a producer pushes to a consumer, but the rule is "the crate that uses the other opens the connection".
9. **Flows: a result matching more than one branch check.** First match only, or every match?
10. **Live streams and auto-eject.** Is a long stream (live captions) one job that blocks ejection, or a series of jobs with idle gaps?
11. **Replay after "done".** A repeated job gets the same reply, but the temp file carrying a big reply is deleted after "done". Keep big replies, or rebuild them?
12. **Upgrades on Windows.** A running program file can't be replaced in place on Windows. (Low priority while Windows is "later".)

## 4. Crates

1. **calendar: repeating events.** Expand "every Monday" into each Monday? (Recommended: yes.)
2. **calendar and todo-list: times with no zone.** Read them as your local time instead of UTC? (Recommended: local.)
3. **git-reader: daily summary.** Group by your local day instead of UTC? (Recommended: local.)
4. **web-searcher: provider.** Keep SearXNG (self-hosted, no API key, needs a SearXNG running on 127.0.0.1:8080) or another provider?
5. **downloader: `ring`.** Swap it (C and assembly inside) for pure-Rust `sha2`, which todo-list already uses? (Recommended: yes.)
6. **package-lister: SQLite.** Fedora keeps its RPM list in SQLite, built from C. Keep it? (Recommended: keep; no mature pure-Rust reader exists.)
7. **audio-control: mute.** Speakers only (now), or the mic too?
8. **audio-control: volume.** Capped at 100% (now), or allow boost above 100%?
9. **syncer: `share` / `unshare` / `list`.** The subagent added them for "which folders are synced with which devices". Keep them?
10. **syncer: check against the real API.** It was written from memory of Syncthing's REST API. Check it against the official REST docs, and the default key command `secret-tool lookup application syncthing`.
11. **clock: "passed or failed".** Today `list` says whether the tick was sent. Should it be whether the job the tick started passed (needs flows)?
12. **file-finder.** "Odd permissions" = writable by everyone or special mode bits; "names other systems can't take" = names Windows can't use or that aren't valid text. Right?
13. **clipboard `set`.** The syntax is `set text <text>` or `set image <media-type> <file>`. OK?
14. **contacts.** `list` was dropped because the README doesn't ask for it; `find` with an empty query lists all. OK?

## 5. Not built yet, needs you first

1. **Mail.** Outlook and Gmail need an OAuth sign-in (a browser step). How do you want to sign in?
2. **power-control.** It can shut the machine down, so it was not built unattended. Build it with you present?

## 6. Cleanup (needs your OK)

1. Fix the flaky test `the_fifth_crash_in_ten_minutes_is_not_restarted` (`crates/app/ava-utils/tests/crash.rs:121`, failed once in 3 runs)? (Recommended: yes; no decision needed, just a go.)

## 7. GUI (see [docs/gui.md](docs/gui.md); the plan assumes the Recommended answer for each)

1. **How it's built:** into the one program as `au gui` (Recommended: architecture.md says every crate is built into one program file), or as its own program file (keeps `au` smaller)?
2. **What it is:** a visitor like `au`, outside the tiers (Recommended: it uses every crate, so as a tiered crate it would sit above all of them), or a crate with a manifest and a tier, as "The GUI is its own crate" in architecture.md reads?
3. **Where theme choices are saved:** a `[gui]` section in `config.toml`, written only by the GUI (Recommended: all settings live in `config.toml`), or a file in the GUI's own folder?
4. **Command arguments, first version:** one text box with the usage as a hint (Recommended: works with today's manifests), or a field per argument (every manifest first has to describe its arguments)?
