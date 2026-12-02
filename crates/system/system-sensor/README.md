# system-sensor

Reads how hard the machine is working.

- **Takes:** "read now".
- **Gives:** CPU use, memory use, temperatures (CPU, GPU, drives) and fan speeds where available.
- **Uses:** nothing. It is a source (tier 0).
- **Rules:** one reading per request, never sampling in the background; repeated readings come from the wiring (clock → system-sensor). It reads the kernel's own figures (/proc, /sys, hwmon) with no extra tools. Battery, network and drive health are their own crates.
