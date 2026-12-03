# meeting-notes

Turns a recorded call or meeting into notes: what was discussed, what was decided, and who is doing what by when.

- **Depends on:** transcriber, summariser, speaker-splitter, voice-identifier (tier 5).
- **Depended by:** nothing.
- **Rules:**
  - It works only from the transcript. Decisions and tasks must be said in the recording, never inferred or invented.
  - Each action item links to the moment in the recording it came from.
  - Action items can be handed to todo-list by the wiring; it never adds tasks itself.
  - Recording other people has legal rules in some places; telling them is the user's call.
