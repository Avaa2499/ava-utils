# bulk-renamer

Renames many files at once, by a pattern or with names it is handed.

- **Depends on:** file-finder (tier 1).
- **Depended by:** nothing. Names can come from anywhere: invoice-reader for receipts, metadata-probe for a photo's date taken.
- **Predicted usefulness:** 6/10. Photos by date, numbered episodes, clean download names, named receipts.
- **Rules:**
  - It shows the before and after list first, and renames only after the user confirms or a rule they set allows it.
  - It never lets two files end up with the same name; it refuses the whole batch rather than half-renaming it.
  - It keeps a record of old and new names, so a batch can be undone.
