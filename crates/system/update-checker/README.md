# update-checker

Checks which installed software has updates waiting.

- **Depends on:** package-lister (tier 1).
- **Depended by:** updater, notifier.
- **Rules:**
  - It covers system packages (dnf) and Flatpaks, like package-lister.
  - It only checks; it never installs.
  - Security fixes are marked separately, so they can get a more urgent alert.
