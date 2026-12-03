# Run once, then exit

Time and CPU per job when a crate is started for one job and exits (2,000 jobs, 3 runs).

## Current results

Machine: matches `../machine.txt` (checked with the rule before running), kernel `6.18.44-fc-v1157`. Date: 2026-12-03.

```
per run-once job: wall 1562 us, CPU 1519 us (starter 85 + crate 1434)
per run-once job: wall 1549 us, CPU 1495 us (starter 89 + crate 1405)
per run-once job: wall 1491 us, CPU 1448 us (starter 88 + crate 1360)
```

## Earlier results (different machine setup)

Earlier run (2026-12-02, before the rule existed): kernel `6.18.44-fc-v1098`, RAM total 16,473,200 kB. Same CPU model and caches were reported, but microcode and flags were not recorded. Kept for comparison only.

```
per run-once job: wall 1360 us, CPU 1317 us (starter 62 + crate 1254)
per run-once job: wall 1354 us, CPU 1331 us (starter 64 + crate 1266)
per run-once job: wall 1378 us, CPU 1353 us (starter 63 + crate 1290)
```
