# document-converter

Splits, joins and fills PDFs, turns images into a PDF, and converts between ebook formats.

- **Depends on:** file-finder (tier 1).
- **Depended by:** searchable-pdf.
- **Predicted usefulness:** 6/10. Paperwork chores: join scanned receipts into one PDF, pull pages out, fill in a form, put an EPUB on an e-reader.
- **Rules:**
  - Document in, different document out: the documents twin of media-converter.
  - It always writes a new file and never changes the original.
  - It changes a document's form, not what it says; pulling text out is text-extractor's job.
