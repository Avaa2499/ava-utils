# drive-health-reader

Reads each drive's health (SMART): failing sectors, wear, temperature, hours powered on.

- **Depends on:** nothing (tier 0).
- **Depended by:** threshold-watcher ("this drive is failing").
- **Predicted usefulness:** 8/10. The warning before a drive dies and takes data with it.
- **Rules:**
  - It reads health through the system's disk service (udisks), which exposes it without root for most SATA and NVMe drives. A drive it cannot read is reported as "unknown", never "healthy".
  - It reads when asked and never starts drive self-tests by itself.
  - It only reports. What counts as failing is threshold-watcher's rule.
