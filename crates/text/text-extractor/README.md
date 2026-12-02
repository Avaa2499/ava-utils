# text-extractor

Pulls the plain text out of a document: PDF, Word, OpenDocument, HTML, EPUB, Markdown.

- **Depends on:** file-finder, downloader (tier 1).
- **Depended by:** keyword-extractor, text-embedder, summariser, invoice-reader, secret-finder, translator, document-index.
- **Predicted usefulness:** 9/10. The AI cannot read a PDF or a web page until this turns it into text.
- **Rules:**
  - It reads the text a document already contains. A scanned PDF that is only pictures of pages is reported as such (for ocr), never returned as empty text.
  - It keeps structure where the format has it (headings, paragraphs, tables as rows).
  - It also gives a word count and a reading time. The reading speed (words per minute) is an input, default about 230. A crate that learns the user's real speed would own that number as its own record, and the wiring hands it in; text-extractor never works it out itself.
  - It never changes the document.
