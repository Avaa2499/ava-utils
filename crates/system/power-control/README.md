# power-control

Sleeps, shuts down, restarts or locks the machine. This crate is planned.

- **Depends on:** nothing (tier 0).
- **Depended by:** nothing directly; driven by the wiring (clock → "sleep at 02:00 if idle", the AI → "shut down after this download").
- **Rules:**
  - It goes through the system's power service (logind) and needs no root.
  - Sleep, restart, shutdown and lock all need a yes that makes sure the user is certain. A flow can trigger each action. Approving the flow counts as the yes for every run. A run does not ask again.
  - Every action has a 10 second delay. The warning stays visible for all 10 seconds, including in an approved flow.
  - For shutdown and restart, power-control asks programs to close cleanly after the warning. It kills programs still open after 30 seconds. Sleep and lock leave all programs open.
