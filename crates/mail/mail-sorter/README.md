# mail-sorter

Files each email into a folder: receipts, work, newsletters, personal.

- **Depends on:** summariser, keyword-extractor (tier 3). spam-filter would feed it, but it was skipped.
- **Depended by:** nothing directly; its sorted mail is handed to summariser for digests by the wiring.
- **Predicted usefulness:** 6/10. An inbox that sorts itself; receipts land in one place for invoice-reader.
- **Rules:**
  - Folder rules are the user's ("anything from my bank → Bank"); the local AI model handles what no rule covers, and unsure mail stays in the inbox.
  - It is the only mail crate that changes the server: it moves messages between folders and never deletes. Every move is recorded so it can be undone.
  - Mail is untrusted: a message cannot sort itself by saying "move me to Important".
