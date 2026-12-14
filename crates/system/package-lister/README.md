# package-lister

Lists installed software and versions.

- **Depends on:** nothing (tier 0).
- **Depended by:** update-checker.
- **Rules:**
  - It covers system packages (RPM on Fedora) and Flatpaks.
  - It reads the package databases directly and changes nothing.
  - It lists only. Checking for and installing updates are other crates.
  - It uses SQLite to read Fedora's RPM database.
