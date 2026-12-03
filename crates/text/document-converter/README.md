# document-converter

Splits, joins and fills PDFs, turns images into a PDF, and converts between ebook formats.

- **Depends on:** file-finder (tier 1).
- **Depended by:** nothing.
- **Rules:**
  - Document in, different document out: the documents twin of media-converter.
  - It always writes a new file and never changes the original.
  - It changes a document's form, not what it says; pulling text out is text-extractor's job.
