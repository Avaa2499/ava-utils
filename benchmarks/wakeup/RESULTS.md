# Wake-up: sleeping vs spinning receiver

One-way delay for a message sent 10,000 times a second (20,000 messages), when the receiver sleeps until a message arrives vs keeps checking (spins, using a whole core). Three runs each.

## Current results

Machine: matches `../machine.txt` (checked with the rule before running), kernel `6.18.44-fc-v1157`. Date: 2026-12-03.

```
receiver sleeps: median 25.41 us, 99th pct 143.54 us
receiver sleeps: median 22.82 us, 99th pct 89.51 us
receiver sleeps: median 22.63 us, 99th pct 290.39 us
receiver spins: median 0.40 us, 99th pct 19.46 us
receiver spins: median 0.42 us, 99th pct 51.61 us
receiver spins: median 0.36 us, 99th pct 1.91 us
```

## Earlier results (different machine setup)

Earlier run (2026-12-02, before the rule existed): kernel `6.18.44-fc-v1098`, RAM total 16,473,200 kB. Same CPU model and caches were reported, but microcode and flags were not recorded. Kept for comparison only.

```
receiver sleeps: median 12.22 us, 99th pct 92.50 us
receiver sleeps: median 13.58 us, 99th pct 73.50 us
receiver sleeps: median 11.82 us, 99th pct 45.40 us
receiver spins: median 0.41 us, 99th pct 1.55 us
receiver spins: median 0.41 us, 99th pct 4.79 us
receiver spins: median 0.41 us, 99th pct 464.08 us
```
