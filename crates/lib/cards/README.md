# cards

Library crate (shared code, not a tool). Reads and writes the line format that iCalendar (`.ics`: events, to-dos) and vCard (`.vcf`: contacts) share.

- **Used by:** calendar, todo-list, contacts.
- **Rules:**
  - Handles the shared parts only: line folding and unfolding, escaping, property and parameter parsing, durations, and safe (atomic) file writes.
  - Knows nothing about events, tasks or contacts; each crate keeps its own meaning on top.
  - A change here is tested against all three crates that use it.
