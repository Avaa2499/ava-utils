# duplicate-finder

Finds copies: files with identical contents, or (for images) pictures that look the same, whatever their names or folders.

- **Depends on:** hasher, media-converter (tier 2).
- **Depended by:** dedupe-planner, storage-report, best-shot-picker.
- **Predicted usefulness:** 6/10. The same video five times, a photo imported twice, an installer downloaded three times; often tens of GB on a big drive.
- **Rules:**
  - Strictness is a setting. **Exact** (any file): same hash means same contents. Sizes are compared first, so only files of equal size get hashed.
  - **Look-alike** (images): a perceptual fingerprint from small previews (from media-converter), so resized or re-saved copies and burst shots still group. How alike counts as alike is a setting.
  - It only reports groups and never deletes; choosing which copy to keep is dedupe-planner's job.
  - Hard links (one file, two names) are not duplicates, and it says so rather than offering to free space that is not used twice.
