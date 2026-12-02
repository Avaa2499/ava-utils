# attachment-saver

Saves email attachments as files.

- **Depends on:** mail-parser (tier 2).
- **Depended by:** nothing; the saved files can be handed to anything that takes files.
- **Predicted usefulness:** 6/10. Receipts, tickets and documents land as files automatically.
- **Rules:**
  - It saves into its own folder, one subfolder per message, and never overwrites.
  - It never opens or runs what it saves; attachments are untrusted files.
  - It keeps a record of which message each file came from.
