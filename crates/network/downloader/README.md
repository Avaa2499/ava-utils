# downloader

Downloads a file from a URL.

- **Depends on:** nothing (tier 0).
- **Depended by:** metadata-probe, text-extractor, compression, media-converter.
- **Rules:**
  - Takes: a URL.
  - Gives: the downloaded file's path.
  - It downloads, resumes a broken download and retries; nothing else.
  - A broken download's part file is kept so it can resume, and deleted once it hasn't changed for 24 hours (setting `part_expiry_hours`).
  - It never decides what to download: links come from the user.
  - Files go to one downloads folder that nothing watches.
  - A web page is just a file to it; reading it is text-extractor's job.
  - The downloader hashes with `sha2`. It depends on `ring` only through the TLS library that `ureq` uses.
