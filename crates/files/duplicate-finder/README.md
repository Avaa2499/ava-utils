# duplicate-finder

Finds files with identical contents, whatever their names or folders.

- **Depends on:** hasher (tier 2).
- **Depended by:** dedupe-planner, storage-report.
- **Predicted usefulness:** 6/10. The same video five times, a photo imported twice, an installer downloaded three times; often tens of GB on a big drive.
- **Rules:**
  - Same hash means same contents. Sizes are compared first, so only files of equal size get hashed.
  - It only reports groups and never deletes; choosing which copy to keep is dedupe-planner's job.
  - Hard links (one file, two names) are not duplicates, and it says so rather than offering to free space that is not used twice.
