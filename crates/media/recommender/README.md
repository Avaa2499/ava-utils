# recommender

Suggests what to watch or listen to next, from play history and the user's own library.

- **Depends on:** playback-log, catalog (tier 5).
- **Depended by:** nothing; suggestions go to the wiring.
- **Predicted usefulness:** 6/10. Surfaces forgotten things the user owns; "what should I watch tonight".
- **Rules:**
  - It only suggests from the user's own library (catalog), never from an online service. No history leaves the machine.
  - It keeps its own record of what it suggested, so it does not repeat itself and can tell whether a suggestion was taken.
  - A "never played" mode lists things the user owns but has never played (forgotten films, albums never heard).
  - Every suggestion comes with a reason ("similar to X, which you finished twice").
  - It never calls player. The wiring can autoplay a suggestion straight away or show it to the user or the AI; each run reads history as it was, so the loop runs across time and never spirals.
