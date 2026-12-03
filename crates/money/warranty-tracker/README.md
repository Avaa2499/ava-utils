# warranty-tracker

Keeps a list of purchases with a warranty and when each one runs out.

- **Depends on:** invoice-reader (tier 3).
- **Depended by:** threshold-watcher ("warranty on X ends next month").
- **Rules:**
  - Each entry links to its receipt, the proof needed for a claim.
  - Warranty length comes from the receipt if stated, otherwise from a per-category default the user sets; entries using a default are marked as assumed.
  - Manual entries are allowed.
