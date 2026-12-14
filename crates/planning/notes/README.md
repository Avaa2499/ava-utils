# notes

Saves, changes and finds Markdown notes. The default path is `<install>/notes/notes/<title>.md`. A relative `folder` starts in the crate's data folder. An absolute `folder` sets the full path.

- The filename keeps the title's case and Unicode. Use 1 to 252 bytes. The title cannot start with a dot or contain a slash or NUL.
- `create <title> <body>` saves exactly the body, which can be empty. An existing title is an error.
- `find-by-title <text>` matches part of the title, ignoring case. Use `""` to find all notes.
- `change <title> [--title <new title>] [--body <new body>]` and `delete <title>` use the exact title. A missing note or an existing rename target gives an error. Giving the same title makes a body change. A rename publishes the new file before it removes the old one. Edits made by another program during the job can be lost. See [TODO item 30](../../../TODO.md). Delete needs approval in the terminal or GUI.

## Design rules

- **Depends on:** nothing (tier 0).
- **Depended by:** nothing.
- Each note is a plain Markdown file in one folder, so any editor can open them without this crate.
- It finds notes by title only; searching inside them is document-index's job.

## Sample reply

Write replies use `Created`, `Changed`, `Renamed` or `Deleted`. Search replies use `Found` with `notes` and `unreadable`.

`au notes create shopping "eggs, milk"`

```json
{"Created":{"title":"shopping","modified_ms":1797281400287}}
```
