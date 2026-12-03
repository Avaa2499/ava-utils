# face-grouper

Groups faces that belong to the same person across all photos.

- **Depends on:** face-finder (tier 2).
- **Depended by:** people.
- **Rules:**
  - It runs locally. Faces are biometric data; nothing leaves the machine.
  - It only groups. Naming a group is people's job, and only the user does it.
  - It never merges two groups unless it is sure; unsure pairs are shown to the user to confirm or split.
