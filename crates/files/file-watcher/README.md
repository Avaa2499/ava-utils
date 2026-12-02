# file-watcher

Reports file changes in watched folders the moment they happen.

- **Depends on:** nothing (tier 0).
- **Depended by:** metadata-probe, hasher, media-converter.
- **Predicted usefulness:** 7/10.
- **Rules:**
  - Takes: a list of folders to watch.
  - Gives: the paths that changed (added, changed, removed), grouped so a burst of edits becomes one message.
  - How: the kernel (inotify) tells it about each change, so it never polls and costs nothing while nothing changes.
  - it only reports changes; listing what exists is file-finder's job.
  - It never watches where crates write (cache and state folders).
  - It misses changes made while it was not running, so a file-finder rescan covers start-up.
