# notifier

Shows desktop pop-ups for every signal: threshold-watcher alerts, updates waiting, crash reports, digests, and what is playing now.

- **Depends on:** threshold-watcher, update-checker, crash-reporter, summariser, player (tier 5).
- **Depended by:** nothing.
- **Predicted usefulness:** 8/10. The single way anything in the toolbox gets the user's attention.
- **Rules:**
  - It sends through KDE's own notification system, so Do Not Disturb, notification history and the phone (KDE Connect) work as usual.
  - Urgency comes from the signal: a failing drive is urgent, a new song playing is quiet.
  - A pop-up can carry buttons ("Back up now"); pressing one only sends a signal to the wiring. The notifier never acts.
  - Repeats of the same alert are merged, not stacked.
