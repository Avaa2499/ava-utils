# mail-fetcher

Fetches new mail from a mail account.

- **Depends on:** nothing (tier 0).
- **Depended by:** mail-parser.
- **Rules:**
  - Takes: a mail account. This crate is planned.
  - Gives: new messages as raw files.
  - It only fetches; it never deletes or moves mail on the server.
  - The login lives in the system keyring, never in a file in the repo or the crate's folder.
  - It remembers which messages it has already fetched (its own data).
  - Sign in through the browser with OAuth.
