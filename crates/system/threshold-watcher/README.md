# threshold-watcher

Turns readings into alerts by the user's rules ("drive failing", "headphones under 15%", "over budget", "meeting starts now", "warranty ends next month").

- **Depends on:** clock, calendar, todo-list, bluetooth, system-sensor, network-sensor, weather-fetcher, drive-health-reader, firmware-lister, expense-log, warranty-tracker (tier 4).
- **Depended by:** notifier.
- **Predicted usefulness:** 8/10. The one place every "tell me when..." lives.
- **Rules:**
  - A rule is a reading, a condition and a message ("drive-health = failing → Drive X is failing, back it up").
  - It fires once when a condition becomes true, not on every check, and again only after it has cleared. No alert storms.
  - It only signals; showing a pop-up is notifier's job.
