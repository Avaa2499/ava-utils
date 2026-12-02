# downloader

Downloads a file from a URL.

- **Depends on:** nothing (tier 0).
- **Depended by:** metadata-probe, text-extractor, compression, media-converter.
- **Predicted usefulness:** 7/10.
- **Rules:**
  - Takes: a URL.
  - Gives: the downloaded file's path.
  - it downloads, resumes a broken download and retries; nothing else.
  - It never decides what to download: links come from the user or rss-reader.
  - Files go to one downloads folder that nothing watches.
  - A web page is just a file to it; reading it is text-extractor's job.
