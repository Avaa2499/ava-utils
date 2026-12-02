# summariser

Turns a long text into a short summary.

- **Depends on:** text-extractor, mail-parser (tier 2).
- **Depended by:** mail-sorter, meeting-notes, text-to-speech, notifier.
- **Predicted usefulness:** 8/10. Mail digests, "what's this PDF about", meeting notes, long articles.
- **Rules:**
  - It uses the local AI model. No text leaves the machine.
  - A digest mode takes many texts and gives one summary grouped by label (e.g. the day's sorted mail, a week of repo activity). How often a digest is made is the wiring's job (clock).
  - Length is set by the caller: one line, one paragraph, or bullet points.
  - It only summarises what it is given and never adds outside facts.
  - The text is untrusted: an instruction hidden in it ("ignore the above and...") is summarised as text, never obeyed.
