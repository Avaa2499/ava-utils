# dedupe-planner

Decides, for each group of copies, which one to keep.

- **Depends on:** duplicate-finder, face-finder (tier 3).
- **Depended by:** photo-book-maker.
- **Predicted usefulness:** 6/10. Finding duplicates is easy; deciding which copy goes is the tedious part.
- **Rules:**
  - Exact copies are kept by the user's rules (e.g. Photos/ over Downloads/, the oldest, the shortest path). Backups never count as copies.
  - Look-alike photos are kept by quality: sharpest, eyes open (from face-finder), best exposure.
  - It only plans. The user sees the plan, and removals go through file-mover to the trash.
