# hasher

Computes a fingerprint (hash) of a file's contents.

- **Depends on:** file-finder, file-watcher (tier 1).
- **Depended by:** duplicate-finder.
- **Predicted usefulness:** 7/10. How duplicates get found and downloads get verified.
- **Rules:**
  - BLAKE3 by default (fast); SHA-256 or MD5 when checking against a published checksum.
  - A "verify" option takes an expected hash (e.g. one a website publishes) and answers match or no match.
  - It remembers each file's hash with its size and modified date, so an unchanged file is never read twice.
  - It only reads; it never changes the file.
  - A hash is not encryption: it proves contents are unchanged, it does not hide them.
