# downloader

Downloads a file from a URL.

- **Takes:** a URL.
- **Gives:** the downloaded file's path.
- **Uses:** nothing. It is a source (tier 0).
- **Rules:** it downloads, resumes a broken download and retries; nothing else. It never decides what to download: links come from the user or rss-reader. Files go to one downloads folder that nothing watches. A web page is just a file to it; reading it is text-extractor's job.
