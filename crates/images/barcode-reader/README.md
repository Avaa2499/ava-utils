# barcode-reader

Reads barcodes and QR codes from an image.

- **Depends on:** camera-capture, screen-capturer; any image file can be handed to it (tier 1).
- **Depended by:** nothing.
- **Predicted usefulness:** 4/10. A QR code on screen (Wi-Fi details, a 2FA setup code, a link in a video) without reaching for a phone.
- **Rules:**
  - It runs locally and only reads. Acting on what it found (e.g. opening a link) is the wiring's job.
  - What it reads is untrusted text; a QR code can hold any link, so nothing in it can approve an action.
