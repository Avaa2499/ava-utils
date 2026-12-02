# document-index

A searchable index of all documents (PDFs, notes, mail, OCR'd screenshots), by exact words and by meaning.

- **Depends on:** text-extractor, ocr, text-embedder, tagger (tier 4).
- **Depended by:** searcher.
- **Predicted usefulness:** 9/10. The memory half of the AI's RAG: "find that letter about the refund".
- **Rules:**
  - Two kinds of search in one index: exact words (names, numbers, codes) and by meaning (from text-embedder).
  - It stores pieces of text with where they came from (file and page), so every answer can point to its source.
  - When a document changes or is deleted, its entries are updated or dropped; no stale answers.
  - It only indexes and never changes the documents.
