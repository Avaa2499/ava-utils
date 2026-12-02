# notes

Saves, changes and finds notes.

- **Takes:** a note to save or change, or "find notes titled X".
- **Gives:** the stored notes.
- **Uses:** nothing. It is a source (tier 0).
- **Rules:** each note is a plain Markdown file in one folder, so any editor can open them without this crate. It finds notes by title only; searching inside them is document-index's job. It never deletes unless asked.
