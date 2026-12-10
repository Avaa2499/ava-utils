# secret-finder

Finds passwords, API keys and tokens left lying in files, and says how exposed the file is.

- **Depends on:** text-extractor (tier 2).
- **Depended by:** nothing.
- **Rules:**
  - It recognises the gitleaks rule set (222 rules: AWS, GitHub, GitLab, Slack, Stripe, OpenAI, Anthropic, GCP, private keys, JWTs and more), plus generic password assignments and high-randomness strings.
  - It honours each rule's keywords, secret group, entropy threshold and allowlists, and the global gitleaks allowlist.
  - It never prints the secret itself: only its type, its location and the first few characters, so the report is not a leak.
  - It reports how exposed the file is: whether group or others can read it, whether it sits in a git repo and is tracked, and whether it lives in a Syncthing, Nextcloud/ownCloud, Dropbox, OneDrive or Google Drive folder.
  - It reads and reports only; it never deletes or edits a file.
- **Rules source:** the gitleaks rule set (MIT), pinned in `rules/GITLEAKS_COMMIT`; licence in `rules/LICENSE-gitleaks`.
