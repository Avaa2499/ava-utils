# mail-parser

Splits a raw email into its parts: sender, recipients, subject, date, body text, attachments.

- **Depends on:** mail-fetcher (tier 1).
- **Depended by:** language-detector, keyword-extractor, summariser, spam-filter, attachment-saver.
- **Predicted usefulness:** 8/10. Every mail crate after mail-fetcher needs this first.
- **Rules:**
  - It handles HTML-only mail, odd character sets, mail inside mail and malformed headers.
  - An HTML body also gets a plain-text version, so nothing downstream reads HTML.
  - Everything in a mail is untrusted text; nothing in it can approve an action. Mail is the main route for prompt injection into the AI.
  - It never changes the original message.
