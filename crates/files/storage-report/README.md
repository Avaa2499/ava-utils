# storage-report

One picture of disk space: what is using it, what is wasted on copies, and what clean-ups freed.

- **Depends on:** disk-usage, duplicate-finder, file-mover (tier 3).
- **Depended by:** nothing.
- **Rules:**
  - It combines biggest folders (disk-usage), space taken by copies (duplicate-finder) and space freed so far (file-mover's record).
  - It only reports; it never deletes or suggests deleting by itself. Plans come from dedupe-planner.
  - A report is built on request; it is not a running monitor.
