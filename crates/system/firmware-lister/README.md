# firmware-lister

Lists devices with updatable firmware (BIOS, SSDs, docks, mice) and their versions.

- **Depends on:** nothing (tier 0).
- **Depended by:** threshold-watcher ("firmware update available for X").
- **Rules:**
  - It reads from the system's firmware service (fwupd) and never installs anything.
