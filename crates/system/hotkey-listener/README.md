# hotkey-listener

Sends a signal when the user presses a key combo they have set.

- **Depends on:** nothing (tier 0).
- **Depended by:** nothing directly; it triggers things through the wiring (a combo → screen-capturer, a combo → "ask the AI").
- **Predicted usefulness:** 7/10. The quickest way to start anything by hand without a terminal.
- **Rules:**
  - On KDE Wayland it registers through the desktop's global-shortcuts portal, so KDE shows and manages the combos like any other shortcut. It never reads the keyboard directly, which would see every key typed.
  - It only signals. What a combo does is the wiring's call.
