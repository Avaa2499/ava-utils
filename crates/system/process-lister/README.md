# process-lister

Lists the running programs.

- **Depends on:** nothing (tier 0).
- **Depended by:** process-watchdog.
- **Rules:**
  - It reads /proc once per request and never runs in the background.
  - It gives each program's name, pid, CPU and memory use, start time and owner.
  - It only lists. Stopping a program would be a separate crate that needs the user's yes.
