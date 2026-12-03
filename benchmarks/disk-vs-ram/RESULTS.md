# Disk vs RAM: process start

Process start time with the program file on disk vs in RAM (/dev/shm). Median of 200 starts, 3 runs each.

## Current results

Machine: matches `../machine.txt` (checked with the rule before running), kernel `6.18.44-fc-v1157`. Date: 2026-12-03.

```
== from disk
process start (spawn+exec): median 1319.2 us
process start (spawn+exec): median 1281.4 us
process start (spawn+exec): median 1312.0 us
== from RAM (/dev/shm)
process start (spawn+exec): median 1276.9 us
process start (spawn+exec): median 1277.2 us
process start (spawn+exec): median 1352.0 us
```

## Earlier results (different machine setup)

Earlier run (2026-12-02, before the rule existed): kernel `6.18.44-fc-v1098`, RAM total 16,473,200 kB. Same CPU model and caches were reported, but microcode and flags were not recorded. Kept for comparison only.

```
== from disk
process start (spawn+exec): median 1171.5 us / 1169.0 us / 1254.7 us
== from RAM (/dev/shm)
process start (spawn+exec): median 1221.8 us / 1165.5 us / 1210.4 us
```
