# mail-sender

Sends an email.

- **Depends on:** nothing (tier 0).
- **Depended by:** nothing.
- **Predicted usefulness:** 6/10.
- **Rules:**
  - Takes: a message (to, subject, body, attachments) and which account to send from.
  - Gives: sent, or the reason it failed.
  - it sends exactly what it is given and never writes or changes a message.
  - It never sends anything the user has not seen: anything that drafts mail hands the draft to the user first.
  - It uses the same keyring login as mail-fetcher; each keeps its own data.
