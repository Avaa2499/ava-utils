# firmware-lister

Lists devices with updatable firmware (BIOS, SSDs, docks, mice) and their versions.

- **Depends on:** nothing (tier 0).
- **Depended by:** threshold-watcher ("firmware update available for X").
- **Predicted usefulness:** 3/10. Firmware updates matter occasionally (e.g. an SSD firmware fix); KDE Discover also shows them.
- **Rules:**
  - It reads from the system's firmware service (fwupd) and never installs anything.
