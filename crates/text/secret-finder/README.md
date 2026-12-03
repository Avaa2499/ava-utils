# secret-finder

Finds passwords, API keys and tokens left lying in files.

- **Depends on:** text-extractor (tier 2).
- **Depended by:** nothing.
- **Rules:**
  - It recognises known key formats (GitHub, OpenAI, AWS and others) and high-randomness strings, and reports where each one is.
  - It never prints the secret itself: only its type, its location and the first few characters, so the report is not a leak.
  - It reads and reports only; it never deletes or edits a file.
