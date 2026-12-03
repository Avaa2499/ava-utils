# ocr

Reads the text in an image: screenshots, photos of documents, signs, scanned pages.

- **Depends on:** screen-capturer, clipboard; any image file can be handed to it (tier 1).
- **Depended by:** keyword-extractor, invoice-reader, document-index, text-embedder, translator.
- **Rules:**
  - It runs locally (e.g. Tesseract, or a local vision model later). No image leaves the machine.
  - It gives the text plus where each line sits in the image, so a translation overlay can sit on top of the original.
  - It never changes the image.
