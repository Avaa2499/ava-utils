# usb-watcher

Reports when a USB device is plugged in or removed.

- **Depends on:** nothing (tier 0).
- **Depended by:** file-mover.
- **Predicted usefulness:** 5/10. Handy for "plug in the camera card and the photos get copied" or "plug in the backup drive and it backs up".
- **Rules:**
  - It listens to the system's own events (udev, udisks) and never polls.
  - It reports and nothing else. Plugging in a drive never copies or deletes anything by itself; that is the wiring's call.
  - It reports any USB device (drive, phone, controller) with its name, size and where it is mounted.
