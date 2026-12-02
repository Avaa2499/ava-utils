# audio-control

Sets the volume, mutes, and switches the sound output (speakers or headphones) and input (which mic).

- **Depends on:** nothing (tier 0).
- **Depended by:** nothing directly; driven by the wiring (a hotkey → "switch to headphones", the AI → "turn it down").
- **Predicted usefulness:** 6/10. Switching speakers and headphones in one step, and sound control for the AI.
- **Rules:**
  - It talks to PipeWire, never to the hardware directly.
  - It changes only what it is asked to; it never adjusts volume by itself.
  - It also reports the current state: volume, mute, active output and input.
