# mail-fetcher

Fetches new mail from a mail account.

- **Depends on:** nothing (tier 0).
- **Depended by:** mail-parser.
- **Predicted usefulness:** 7/10.
- **Rules:**
  - Takes: a mail account (IMAP server and login).
  - Gives: new messages as raw files.
  - it only fetches; it never deletes or moves mail on the server.
  - The login lives in the system keyring, never in a file in the repo or the crate's folder.
  - It remembers which messages it has already fetched (its own data).
  - To check when building: large providers (e.g. Outlook.com, Gmail) need an OAuth sign-in rather than a plain password.
