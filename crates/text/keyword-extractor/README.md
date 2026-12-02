# keyword-extractor

Picks out the readable key words and topics in a piece of text ("tax", "refund", "2025"). For search by meaning or "find similar", use text-embedder instead.

- **Depends on:** text-extractor, ocr, mail-parser (tier 2).
- **Depended by:** tagger, mail-sorter.
- **Predicted usefulness:** 5/10. Lets documents, mail and media get tagged and sorted by topic without manual labels.
- **Rules:**
  - It runs locally: word statistics for quick jobs, the local AI model when real understanding is needed.
  - It gives words and topics with a weight, and never changes the text.
  - It reads untrusted text but only produces labels, so nothing it outputs can trigger an action.
