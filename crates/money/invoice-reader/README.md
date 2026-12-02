# invoice-reader

Pulls the key facts out of a receipt or invoice: total, date, who from, VAT, and what was bought.

- **Depends on:** ocr, text-extractor (tier 2).
- **Depended by:** expense-log, warranty-tracker, tax-pack.
- **Predicted usefulness:** 6/10. The root of the money group; without it every number is typed in by hand.
- **Rules:**
  - It uses the local AI model to read the document, plus simple checks (items add up to the total, the date is a real date). A receipt that fails is marked "unsure" for the user to check, never saved silently.
  - It gives each fact with where it was found, so any number can be traced back to the receipt.
  - It only reads; it never moves, renames or deletes the receipt.
