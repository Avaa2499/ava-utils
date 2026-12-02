# text-to-speech

Reads text aloud, or saves it as an audio file.

- **Depends on:** summariser, translator (tier 4). Any text can be handed to it.
- **Depended by:** audiobook-maker, dubber.
- **Predicted usefulness:** 7/10. The AI's voice; reads the morning digest, turns articles into audio, the "speak" half of live translation.
- **Rules:**
  - It runs a speech model locally (e.g. Piper, or a newer local voice model). No text leaves the machine.
  - It speaks in one of the model's own synthetic voices, chosen by the user. It does not clone anyone's voice.
  - It speaks exactly the text it is given and never rewords it.
