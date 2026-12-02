# text-extractor

Pulls the plain text out of a document: PDF, Word, OpenDocument, HTML, EPUB, Markdown.

- **Depends on:** file-finder, downloader (tier 1).
- **Depended by:** language-detector, keyword-extractor, summariser, invoice-reader, reading-time, secret-finder, translator, document-index.
- **Predicted usefulness:** 9/10. The AI cannot read a PDF or a web page until this turns it into text.
- **Rules:**
  - It reads the text a document already contains. A scanned PDF that is only pictures of pages is reported as such (for ocr), never returned as empty text.
  - It keeps structure where the format has it (headings, paragraphs, tables as rows).
  - It never changes the document.
