# expense-log

Keeps a running list of what the user spent (date, amount, who, category), and totals it by month and category.

- **Depends on:** invoice-reader (tier 3).
- **Depended by:** tax-pack, threshold-watcher ("over budget").
- **Predicted usefulness:** 6/10. "What did I spend on food this month?" from receipts, with no spreadsheet.
- **Rules:**
  - It owns the spending records. Each entry links back to its receipt, so every number can be checked.
  - Monthly totals per category are a summary of its own records.
  - Categories are the user's; the local AI suggests one for new entries, and unsure ones are marked for the user.
  - Manual entries (cash, a missing receipt) are allowed and marked as manual.
