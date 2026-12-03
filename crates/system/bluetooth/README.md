# bluetooth

Lists paired and nearby Bluetooth devices, whether each is connected, and its battery level.

- **Depends on:** nothing (tier 0).
- **Depended by:** threshold-watcher ("headphones under 15%").
- **Rules:**
  - It reads from the system's Bluetooth service (BlueZ) when asked, and listens for connect and disconnect events instead of polling.
  - It only lists. Pairing and connecting would be separate crates if ever wanted.
