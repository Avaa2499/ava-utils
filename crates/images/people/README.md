# people

Puts names on face groups ("this person is Sam"), so photos can be found by who is in them.

- **Depends on:** face-grouper (tier 3).
- **Depended by:** photo-albums.
- **Predicted usefulness:** 5/10. Turns "person #4" into "every photo of Sam".
- **Rules:**
  - Only the user names people. It never guesses a name from a filename, a caption or the internet.
  - Names and faces stay on this machine in its own records; nothing is written into the photos.
  - Removing a person removes their name and grouping everywhere it was used.
