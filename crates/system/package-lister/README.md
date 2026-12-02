# package-lister

Lists installed software and versions.

- **Depends on:** nothing (tier 0).
- **Depended by:** update-checker.
- **Predicted usefulness:** 5/10. For the AI ("is X installed, which version"), and as the input to update-checker and updater.
- **Rules:**
  - It covers system packages (RPM on Fedora) and Flatpaks.
  - It reads the package databases directly and changes nothing.
  - It lists only. Checking for and installing updates are other crates.
