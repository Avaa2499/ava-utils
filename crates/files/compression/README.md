# compression

Lists, unpacks and packs compressed files (zip, tar, tar.gz, 7z, zst).

- **Depends on:** file-finder, downloader (tier 1).
- **Depended by:** nothing yet; downloads and attachments that are archives are handed to it.
- **Rules:**
  - List, unpack and pack are three directions of one job using the same format libraries, so one crate.
  - It unpacks into a fresh folder of its own, never over existing files, and refuses entries that try to escape that folder (`../`).
  - It never deletes the archive or the originals after packing or unpacking.
  - Unpack stops, and publishes nothing, when less than `min_free_mib` MiB (default 5120) is free on the disk that holds its output folder.
