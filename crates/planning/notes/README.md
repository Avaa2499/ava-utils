# notes

Saves, changes and finds notes.

- **Depends on:** nothing (tier 0).
- **Depended by:** nothing.
- **Predicted usefulness:** 6/10.
- **Rules:**
  - Takes: a note to save or change, or "find notes titled X".
  - Gives: the stored notes.
  - each note is a plain Markdown file in one folder, so any editor can open them without this crate.
  - It finds notes by title only; searching inside them is document-index's job.
  - It never deletes unless asked.
