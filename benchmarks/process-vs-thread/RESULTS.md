# Process vs thread

Start-up time, idle memory, message round trip and panic containment for threads vs processes of the same program file. Each line is the median of 200 tries; the program was run 3 times. The second block is the same test with the program statically linked.

## Current results

Machine: matches `../machine.txt` (checked with the rule before running), kernel `6.18.44-fc-v1157`. Date: 2026-12-03.

```
--- run 1
thread start: median 107.7 us
process start (spawn+exec): median 1515.0 us
fork from running parent: median 412.8 us
100 idle threads: +648 kB total, 6.5 kB each
1 idle process(es): 674 kB PSS each
50 idle process(es): 178 kB PSS each
round trip 64 B: channel 44.59 us, unix socket 44.55 us
round trip 1048576 B: channel 124.56 us, unix socket 485.00 us
thread panicked: true, process still alive
--- run 2
thread start: median 85.1 us
process start (spawn+exec): median 1330.7 us
fork from running parent: median 414.9 us
100 idle threads: +648 kB total, 6.5 kB each
1 idle process(es): 642 kB PSS each
50 idle process(es): 177 kB PSS each
round trip 64 B: channel 48.55 us, unix socket 46.68 us
round trip 1048576 B: channel 142.41 us, unix socket 613.38 us
thread panicked: true, process still alive
--- run 3
thread start: median 105.2 us
process start (spawn+exec): median 1511.1 us
fork from running parent: median 390.5 us
100 idle threads: +648 kB total, 6.5 kB each
1 idle process(es): 650 kB PSS each
50 idle process(es): 178 kB PSS each
round trip 64 B: channel 50.21 us, unix socket 45.73 us
round trip 1048576 B: channel 122.70 us, unix socket 583.25 us
thread panicked: true, process still alive

=== statically linked
--- run 1
process start (spawn+exec): median 1057.0 us
1 idle process(es): 830 kB PSS each
50 idle process(es): 130 kB PSS each
--- run 2
process start (spawn+exec): median 1181.2 us
1 idle process(es): 800 kB PSS each
50 idle process(es): 130 kB PSS each
--- run 3
process start (spawn+exec): median 986.6 us
1 idle process(es): 858 kB PSS each
50 idle process(es): 130 kB PSS each
```

## Earlier results (different machine setup)

Earlier run (2026-12-02, before the rule existed): kernel `6.18.44-fc-v1098`, RAM total 16,473,200 kB. Same CPU model and caches were reported, but microcode and flags were not recorded. Kept for comparison only.

```
--- run 1
thread start: median 49.4 us
process start (spawn+exec): median 1315.3 us
fork from running parent: median 397.6 us
100 idle threads: +648 kB total, 6.5 kB each
1 idle process(es): 648 kB PSS each
50 idle process(es): 177 kB PSS each
round trip 64 B: channel 25.88 us, unix socket 24.13 us
round trip 1048576 B: channel 79.85 us, unix socket 373.53 us
thread panicked: true, process still alive
--- run 2
thread start: median 55.8 us
process start (spawn+exec): median 1217.9 us
fork from running parent: median 394.7 us
1 idle process(es): 674 kB PSS each
round trip 64 B: channel 30.24 us, unix socket 27.82 us
round trip 1048576 B: channel 78.18 us, unix socket 373.60 us
--- run 3
thread start: median 57.1 us
process start (spawn+exec): median 1219.1 us
fork from running parent: median 361.9 us
1 idle process(es): 678 kB PSS each
round trip 64 B: channel 27.15 us, unix socket 25.56 us
round trip 1048576 B: channel 82.71 us, unix socket 393.93 us

=== statically linked (2 runs)
process start (spawn+exec): median 906.3 us / 889.0 us
1 idle process(es): 826 kB PSS each
50 idle process(es): 130 kB PSS each
```
