# text-embedder

Turns a piece of text into a list of numbers that captures its meaning (an embedding), so texts can be compared by meaning. For readable keywords, use keyword-extractor instead.

- **Depends on:** text-extractor, ocr, mail-parser (tier 2).
- **Depended by:** document-index (search by meaning).
- **Predicted usefulness:** 7/10. Search by meaning ("tax refund" finds a letter saying "HMRC repayment"), "find similar", and the retrieval half of RAG for the AI.
- **Rules:**
  - It runs a small embedding model locally. No text leaves the machine.
  - Every embedding records which model made it; embeddings from different models are never compared.
  - It only produces numbers and never changes the text.
