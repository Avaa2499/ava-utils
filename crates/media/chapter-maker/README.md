# chapter-maker

Splits a long video into named chapters ("Intro", "Setting up the build", "Q&A").

- **Depends on:** scene-splitter, transcriber (tier 3).
- **Depended by:** catalog.
- **Predicted usefulness:** 5/10. Jumpable lectures, streams and meetings, and a table of contents for the AI.
- **Rules:**
  - Breaks go where the scene and the topic of the speech change; the local AI model names each chapter from what is said.
  - It gives chapter times and names. Writing them into the video is a media-converter job, as a new copy.
  - It never invents a topic the speech does not cover.
