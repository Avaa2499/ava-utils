# file-watcher

Reports file changes in watched folders the moment they happen.

- **Depends on:** nothing (tier 0).
- **Depended by:** metadata-probe, hasher, media-converter.
- **Rules:**
  - Takes: a list of folders to watch.
  - Gives: the paths that changed (added, changed, removed), grouped so a burst of edits becomes one message.
  - How: the kernel (inotify) tells it about each change, so it never polls and costs nothing while nothing changes.
  - It only reports changes; listing what exists is file-finder's job.
  - It never watches where crates write: nothing inside the install folder, which holds every crate's own folder.
  - It misses changes made while it was not running, so a file-finder rescan covers start-up.
