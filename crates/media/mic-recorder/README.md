# mic-recorder

Records audio from a microphone.

- **Takes:** which microphone, plus start and stop (or a length).
- **Gives:** an audio file.
- **Uses:** nothing. It is a source (tier 0).
- **Rules:** it only records when asked, never on its own or on a timer. It records and saves; cleaning up the sound (normaliser, silence-cutter) and turning speech into text (transcriber) are other crates.
