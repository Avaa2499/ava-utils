# git-reader

Reads a git repo's commits, branches and uncommitted changes.

- **Depends on:** nothing (tier 0).
- **Depended by:** nothing yet.
- **Predicted usefulness:** 5/10. Useful for the AI ("what did I change this week", "which repos have unpushed work").
- **Rules:**
  - It only reads; it never commits, pushes or changes a repo.
  - It reads the repo through a library, without running the git program.
  - A "summary" option counts changes per day, per file and per repo over a time range.
  - It is given a repo folder. Finding every repo on the machine is file-finder's job.
