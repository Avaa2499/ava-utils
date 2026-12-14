# mail-sender

Sends an email. This crate is planned.

- **Depends on:** nothing (tier 0).
- **Depended by:** nothing.
- **Rules:**
  - Takes: a message (to, subject, body, attachments) and which account to send from.
  - Gives: sent, or the reason it failed.
  - It sends exactly what it is given and never writes or changes a message.
  - It never sends anything the user has not seen: anything that drafts mail hands the draft to the user first.
  - It uses the same browser OAuth sign-in and system keyring login as mail-fetcher. Each keeps its own data.
