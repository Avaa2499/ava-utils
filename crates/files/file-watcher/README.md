# file-watcher

Reports file changes in watched folders the moment they happen.

- **Takes:** a list of folders to watch.
- **Gives:** the paths that changed (added, changed, removed), grouped so a burst of edits becomes one message.
- **Uses:** nothing. It is a source (tier 0).
- **How:** the kernel (inotify) tells it about each change, so it never polls and costs nothing while nothing changes.
- **Rules:** it only reports changes; listing what exists is file-finder's job. It never watches where crates write (cache and state folders). It misses changes made while it was not running, so a file-finder rescan covers start-up.
