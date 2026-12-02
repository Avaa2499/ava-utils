# weather-fetcher

Gets the weather forecast for a place.

- **Depends on:** nothing (tier 0).
- **Depended by:** threshold-watcher ("rain at 15:00").
- **Predicted usefulness:** 5/10. Useful in a morning summary and for asking the AI.
- **Rules:**
  - It uses a free forecast service that needs no account (e.g. Open-Meteo), and fetches only when asked.
  - The place is given as a town or coordinates. It never looks up the user's location by itself.
