# system-sensor

Reads how hard the machine is working.

- **Depends on:** nothing (tier 0).
- **Depended by:** process-watchdog, threshold-watcher.
- **Predicted usefulness:** 6/10.
- **Rules:**
  - Takes: "read now".
  - Gives: CPU use, memory use, temperatures (CPU, GPU, drives) and fan speeds where available.
  - one reading per request, never sampling in the background; repeated readings come from the wiring (clock → system-sensor).
  - It reads the kernel's own figures (/proc, /sys, hwmon) with no extra tools.
  - Battery, network and drive health are their own crates.
