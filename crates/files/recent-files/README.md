# recent-files

Lists files the user opened recently, with when and in which app.

- **Depends on:** nothing (tier 0).
- **Depended by:** nothing yet.
- **Predicted usefulness:** 5/10. Mostly for the AI: "what was I working on yesterday", "reopen that PDF from this morning".
- **Rules:**
  - It reads the desktop's own recent-files list (recently-used.xbel, written by KDE apps) and changes nothing.
  - It only knows files opened through desktop apps, not ones opened from a terminal.
