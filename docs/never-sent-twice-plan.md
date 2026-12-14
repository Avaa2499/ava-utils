# Plan: a job is never sent twice

Proposed 2026-12-14 for [TODO item 88](../TODO.md). Not approved and not built. The sizes are a subagent's estimates.

Ava, start with the shared disk-write helper and a crash test that counts job submissions. The test should see one submission, a new crate PID, and the final reply from the restarted crate.

## How it works today

- The CLI and GUI use `visitor::run`. It checks approval, starts the crate, and makes one random job ID. `send_job_restarting` keeps the request and sends it again with that ID after a dropped connection. The crash test expects this resend. [visitor.rs:65](../crates/app/ava-utils/src/visitor.rs#L65) · [serve.rs:412](../crates/lib/au-core/src/serve.rs#L412) · [crash.rs:47](../crates/app/ava-utils/tests/crash.rs#L47)
- The server sends `Received` before it even parses the job. It starts a worker that calls `CrateAdapter::run`. The adapter has no recovery hook. `RealCtx` loads current settings and gets its stop flag from the connection. A disconnect sets that flag and removes the connection’s reply files. There is no shared saved request or final reply. [serve.rs:154](../crates/lib/au-core/src/serve.rs#L154) · [serve.rs:259](../crates/lib/au-core/src/serve.rs#L259) · [adapter.rs:9](../crates/lib/au-core/src/adapter.rs#L9) · [ctx.rs:120](../crates/lib/au-core/src/ctx.rs#L120) · [link.rs:120](../crates/lib/au-core/src/link.rs#L120)
- The restart code probes with `hello`, uses the alive and restart locks to coordinate visitors, and waits 1, 2, 4, then 8 seconds after crashes. It stops automatic restart at the fifth crash in 10 minutes. The locks control who starts the process. They carry no job state. [locks.rs:350](../crates/lib/au-core/src/locks.rs#L350)

## Save once, reconnect by ID

Use `au-core` for a versioned record under `<crate>/jobs/inbox/<hash-of-id>/`. Save the ID, canonical request hash, request, recovery state, and final reply or reply-file reference. Save the resolved paths, input identities, and settings that affect recovery before using them. Keep credentials out of the record where possible. The crate owns its work checkpoints and knows how to verify them.

Sync each new directory in its parent. For each record update, write a private temp file in the same directory, sync the file, rename it, then sync the directory. Send `Received` and start work only after the request is durable. Before a visible change, sync the plan and any staged files it names. After the change, sync the affected directories and save the checkpoint or reply before clearing the plan. Save the final reply before sending `Done`. Protect files named by live or failed records from temp cleanup.

The visitor sends `Data` once. After a drop, including a failed write with unknown delivery, it uses the existing restart path and sends `Attach(job_id, request_hash)`. The crate loads its records under the alive lock and schedules recovery before conflicting new work. `Attach` waits on that job or returns its saved outcome, using the normal progress and reply frames. A fresh `Data` with the same ID and hash gets `already done` or `already in progress`. A different hash gets `job ID mismatch`. Serialize submission and lookup for each ID so a late submission cannot start after `Attach` reports `did not run`. Keep job state independent of the socket and send an explicit `Cancel` for GUI Stop.

| Crash point | What the waiting sender gets |
|---|---|
| Before the request is saved | `Did not run` once the crate confirms absence in a healthy store and rules out a late submission. An unreadable store gives a storage error. |
| After save, before `Received` or before work starts | The crate starts from its saved request. The sender attaches by ID. |
| During work, including after a change but before its checkpoint | The crate checks the saved plan against the files or service state. It skips proven work and finishes the rest. If the outcome cannot be proved, it reports `outcome unknown` or `recovery failed`. |
| After the reply is saved, during delivery, or before acknowledgement | The crate sends the saved reply again on `Attach`. Acknowledgement can release delivery files. The completed ID stays reserved. |
| During Stop, or at the restart cutoff | Persist the cancel request, settle any change in progress, and save `Stopped` with the partial result when safe. At the cutoff, report that recovery is paused and give the ID for later lookup. |

## What each crate can recover

Paths below are relative to each crate’s `src/` directory.

| Crates | What they save today and what to use |
|---|---|
| **notes, contacts, calendar, todo-list, playback-log, crash-reporter** | Staged changes or report updates plus `.pending` and a reply. Finish those writes from the journal. Require proof of the published file where the code currently assumes a missing stage means success. `notes/jobs.rs:183`, `contacts/jobs.rs:143`, `calendar/jobs.rs:69`, `todo-list/jobs.rs:91`, `playback-log/store.rs:64`, `crash-reporter/store.rs:99`. |
| **file-mover, bulk-renamer, attachment-saver** | File-mover saves the request, next item, pending operation, and partial result. Bulk-renamer saves move phases, undo batches, and replies. Attachment-saver saves staged files and a receipt. Use those records to resume without repeating changes. Record interrupted rollback as a separate outcome. Give file-mover and attachment-saver a real `Stopped` state. `file-mover/jobs.rs:8,144`, `bulk-renamer/jobs.rs:124,232`, `attachment-saver/jobs.rs:35`, `attachment-saver/lib.rs:195`. |
| **compression, encrypter, media-converter, document-converter, downloader** | They save publication journals and replies. Preserve verified stages. Encrypter currently records the output inode but drops the journal if the target is absent. Save the stage path too. Media-converter journals only after all encodes. Checkpoint each finished output. Downloader can resume verified bytes with Range and a strong ETag. Save the chosen destination and durable byte offset. `compression/jobs.rs:107`, `encrypter/jobs.rs:91`, `media-converter/lib.rs:209`, `document-converter/jobs.rs:120`, `downloader/files.rs:190`, `downloader/transfer.rs:49`. |
| **clock, process-watchdog** | Clock commits schedule edits and their replies together in `jobs/state.json`. Process-watchdog saves the applied ID with state, then writes the reply separately. Use that ID to recover the reply without applying the change again. Pin both records until the inbox has the outcome. Clock’s listener saves tick state before emitting, so a crash can lose an event. `clock/store.rs:80`, `clock/listener.rs:102`, `process-watchdog/lib.rs:285`. |
| **syncer, audio-control, clipboard, player, camera-capture** | Syncer and audio-control save replies after calling Syncthing or PipeWire. Sync an attempt record immediately before the call. After a crash, the current setting alone cannot prove who changed it. Clipboard and player already reserve IDs before acting. Camera-capture reserves the output name and can recover a proven published file. For an unproved attempt, return `outcome unknown` or `interrupted` and leave the next action to Ava. `syncer/lib.rs:275`, `audio-control/lib.rs:134`, `clipboard/lib.rs:96`, `player/lib.rs:149`, `camera-capture/jobs.rs:22`. |

Read-only commands can start their computation again under the same saved job. Live watches should report `interrupted` if they cannot recover missed events. A new watch gets a new ID. Player’s live output follows its playback recovery rule above.

## Rollout and tests

1. **Add shared storage helpers · 1–2 days.** Cover item 62’s job records, atomic writes, fixed-length hash keys, and temp ownership. Test long IDs, concurrent writers, disk-full and sync failures. Keep the current protocol working.
2. **Fix the current records · 3–5 days.** For item 31, log red and move permanently broken journals to a unique `.pending.failed` name. Preserve evidence and allow unrelated jobs through. Keep transient failures pending. Fix `Stopped` for item 32 and request matching for item 33. Read old formats. When an old receipt lacks a request hash, block reuse of that ID without claiming a match. Test damaged journals followed by a good job, partial stops, old records, and mismatched requests.
3. **Add crate recovery hooks · 5–8 days.** Keep normal commands working while adding recovery from saved plans and external attempt records. Kill workers at each checkpoint. Verify that completed file changes and external calls each happen once. Test changed inputs, orphan child processes, and a second crash during recovery.
4. **Switch CLI and GUI together · 2–4 days.** Enable durable acceptance, `Attach`, `Cancel`, and item 71’s `already done` response. Update the crash tests to count `Data` frames. Test each crash point in the table, two visitors racing, disconnect versus Stop, large replies, and the restart cutoff. Run `just test` and update Messages when the new path ships.

## Risks and decisions for Ava

The main risks are false proof after another program edits a file, old cleanup deleting a live stage, and disk or config changes during recovery. Validate identities before acting, keep live stages tied to their records, and test upgrades with old journals and receipts. The new socket protocol needs an explicit version check because the default build ID can be the package version. [frame.rs:13](../crates/lib/au-core/src/frame.rs#L13)

1. **What may restart from scratch?** Allow fresh reads and unfinished private work such as an encode with no verified output. Preserve every proven checkpoint. Report interruption for live streams with gaps and uncertainty for external actions that cannot be proved. This defines the limit of item 88’s promise.
2. **How long should IDs stay reserved?** Keep compact ID, hash, and outcome records for the life of the crate’s data. Expire bulky replies using `job_memory_days` once delivery is settled or the retrieval window ends. This keeps old IDs from running again without retaining full requests and replies forever.
