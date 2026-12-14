# notes

Saves, changes and finds notes.

- **Depends on:** nothing (tier 0).
- **Depended by:** nothing.
- **Rules:**
  - Takes: a note to save or change, or "find notes titled X".
  - Gives: the stored notes.
  - Each note is a plain Markdown file in one folder, so any editor can open them without this crate.
  - It finds notes by title only; searching inside them is document-index's job.
  - `delete` needs a yes in the terminal or GUI.
