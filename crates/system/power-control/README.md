# power-control

Sleeps, shuts down, restarts or locks the machine.

- **Depends on:** nothing (tier 0).
- **Depended by:** nothing directly; driven by the wiring (clock → "sleep at 02:00 if idle", the AI → "shut down after this download").
- **Predicted usefulness:** 5/10. Scheduled and conditional power actions ("shut down when the render finishes").
- **Rules:**
  - It goes through the system's power service (logind) and needs no root.
  - Shutdown and restart need the user's yes every time, with a short countdown that can be cancelled. The AI or a schedule can never trigger them silently.
  - Lock and sleep lose nothing, so they need no confirmation.
