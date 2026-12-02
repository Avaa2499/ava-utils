# expense-log

Keeps a running list of what the user spent (date, amount, who, category), and totals it by category over any date range (a month, a tax year).

- **Depends on:** invoice-reader (tier 3).
- **Depended by:** threshold-watcher ("over budget").
- **Predicted usefulness:** 6/10. "What did I spend on food this month?" from receipts, with no spreadsheet.
- **Rules:**
  - It owns the spending records. Each entry links back to its receipt, so every number can be checked.
  - Totals per category over any date range are a summary of its own records. For a tax pack it also lists the receipt files for that range; gathering them (file-mover copy, compression zip) is the wiring's job.
  - Categories are the user's; the local AI suggests one for new entries, and unsure ones are marked for the user.
  - Manual entries (cash, a missing receipt) are allowed and marked as manual.
