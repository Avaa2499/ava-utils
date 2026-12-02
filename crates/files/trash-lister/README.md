# trash-lister

Lists what is in the trash and when each item was deleted.

- **Depends on:** nothing (tier 0).
- **Depended by:** file-mover ("empty anything in the trash older than 30 days").
- **Predicted usefulness:** 4/10. Feeds automatic trash clean-up, and lets the AI answer "did I delete X, and can I get it back?".
- **Rules:**
  - It reads the standard trash folders (freedesktop trash spec, as KDE uses) on every drive.
  - It only lists. Restoring and emptying go through file-mover.
