# updater

Installs the updates update-checker found.

- **Depends on:** update-checker (tier 2).
- **Depended by:** nothing.
- **Predicted usefulness:** 5/10. One-step "update everything", or "install security fixes tonight".
- **Rules:**
  - Every run needs the user's yes, with the list shown first. The AI or a schedule can prepare an update but never install one silently.
  - System packages go through PackageKit (as KDE Discover does), so the system asks for the password itself; the crate never stores or handles it. Per-user Flatpaks need no password.
  - It never reboots. If an update needs a restart it says so, and leaves it to power-control with the user's yes.
