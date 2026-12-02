# network-sensor

Reports whether the machine is online and how fast the connection is.

- **Depends on:** nothing (tier 0).
- **Depended by:** threshold-watcher ("went offline", "back online").
- **Predicted usefulness:** 4/10. Mostly a trigger for other things: hold downloads or syncs while offline, retry them when the connection returns.
- **Rules:**
  - It listens to the system's own connection events (NetworkManager) and never polls.
  - It reports state only: up or down, which connection (wired or Wi-Fi), link speed.
  - Measuring real internet speed means downloading test data, so it only does that when asked.
