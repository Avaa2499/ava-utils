# dedupe-planner

Decides, for each group of copies, which one to keep.

- **Depends on:** duplicate-finder, face-finder (tier 3).
- **Depended by:** nothing.
- **Rules:**
  - Exact copies are kept by the user's rules (e.g. Photos/ over Downloads/, the oldest, the shortest path). Backups never count as copies.
  - Look-alike photos are kept by quality: sharpest, eyes open (from face-finder), best exposure.
  - It only plans. The user sees the plan, and removals go through file-mover to the trash.
