# process-lister

Lists the running programs.

- **Depends on:** nothing (tier 0).
- **Depended by:** process-watchdog.
- **Predicted usefulness:** 6/10. The raw input for "what's eating my CPU or memory" and "did X crash"; the AI uses it for "what's running right now".
- **Rules:**
  - It reads /proc once per request and never runs in the background.
  - It gives each program's name, pid, CPU and memory use, start time and owner.
  - It only lists. Stopping a program would be a separate crate that needs the user's yes.
