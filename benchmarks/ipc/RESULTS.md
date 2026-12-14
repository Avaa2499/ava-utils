# Communication methods (IPC)

One-way delivery time between two separate processes, one message at a time: from the sender starting to send until the receiver holds the whole message. The receiver's "got it" goes back over a separate pipe and isn't timed. 1,000 runs for 64 B, 1 KB and 1 MB; 100 runs for 500 MB and 1 GB. Sizes are binary (1 MB = 1,048,576 bytes); GB/s uses 10^9 bytes.

Machine: kernel `6.18.44-fc-v1157`, the same setup as `../machine.txt`. The full specs check wasn't run beforehand because the rule came later the same day; the kernel matches.

Raw data: `results-2026-12-03.csv` (method, size in bytes, run, nanoseconds). From this directory, run `cargo run -q --bin ipc-summary -- results-2026-12-03.csv` to re-make these tables. The 99th percentile uses nearest rank: the 990th of 1,000 sorted times or the 99th of 100.

Method names: pipe = pipes, unix = socket files, tcp = local network ports, inbox = folder inbox, log = output log, shm = shared memory, mq = kernel mailboxes (crossed off), broker = post office (crossed off).

How each was set up:
- inbox: write to a temp file, save to disk (fsync), rename into the inbox, save the folder (fsync). The receiver is woken by inotify.
- log: append to one log file and save (fsync). The receiver follows the file with inotify. It could read data before the save finished, so it isn't equal to the inbox on durability.
- shm: includes copying the message into shared RAM; the receiver reads it in place.
- mq: 64 KiB pieces, because of the 800 KB per-user queue limit, which this container can't raise.
- broker: a minimal one written for this test (receives the whole message, then forwards it). It shows the cost of the extra hop, not any product.

## 64 B
| method | runs | median | mean | 99th pct | min | max | speed (median) |
|---|---|---|---|---|---|---|---|
| pipe | 1000 | 17.4 µs | 15.4 µs | 51.2 µs | 1.6 µs | 172.0 µs | 0.00 GB/s |
| unix | 1000 | 20.0 µs | 21.4 µs | 52.6 µs | 7.7 µs | 110.2 µs | 0.00 GB/s |
| tcp | 1000 | 21.9 µs | 23.2 µs | 51.3 µs | 5.4 µs | 98.5 µs | 0.00 GB/s |
| inbox | 1000 | 452.6 µs | 478.8 µs | 969.7 µs | 265.3 µs | 3.79 ms | 0.00 GB/s |
| log | 1000 | 37.7 µs | 45.3 µs | 125.1 µs | 5.4 µs | 184.4 µs | 0.00 GB/s |
| shm | 1000 | 20.5 µs | 21.1 µs | 49.8 µs | 10.0 µs | 102.0 µs | 0.00 GB/s |
| mq | 1000 | 22.4 µs | 23.6 µs | 68.2 µs | 5.9 µs | 216.5 µs | 0.00 GB/s |
| broker | 1000 | 41.9 µs | 48.1 µs | 151.0 µs | 36.7 µs | 2.39 ms | 0.00 GB/s |

## 1 KB
| method | runs | median | mean | 99th pct | min | max | speed (median) |
|---|---|---|---|---|---|---|---|
| pipe | 1000 | 17.6 µs | 19.2 µs | 44.1 µs | 14.5 µs | 575.1 µs | 0.06 GB/s |
| unix | 1000 | 19.3 µs | 20.3 µs | 39.6 µs | 4.6 µs | 95.6 µs | 0.05 GB/s |
| tcp | 1000 | 22.2 µs | 25.1 µs | 60.7 µs | 18.6 µs | 591.5 µs | 0.05 GB/s |
| inbox | 1000 | 426.4 µs | 452.7 µs | 921.2 µs | 230.7 µs | 4.64 ms | 0.00 GB/s |
| log | 1000 | 34.3 µs | 39.6 µs | 122.0 µs | 6.8 µs | 150.4 µs | 0.03 GB/s |
| shm | 1000 | 17.4 µs | 19.0 µs | 51.3 µs | 12.2 µs | 105.4 µs | 0.06 GB/s |
| mq | 1000 | 17.9 µs | 20.0 µs | 50.9 µs | 3.8 µs | 323.1 µs | 0.06 GB/s |
| broker | 1000 | 41.5 µs | 47.7 µs | 145.9 µs | 37.1 µs | 275.6 µs | 0.02 GB/s |

## 1 MB
| method | runs | median | mean | 99th pct | min | max | speed (median) |
|---|---|---|---|---|---|---|---|
| pipe | 1000 | 967.1 µs | 1.02 ms | 1.78 ms | 806.9 µs | 2.95 ms | 1.08 GB/s |
| unix | 1000 | 183.8 µs | 196.7 µs | 353.8 µs | 116.9 µs | 1.39 ms | 5.71 GB/s |
| tcp | 1000 | 296.0 µs | 280.9 µs | 470.7 µs | 112.6 µs | 887.7 µs | 3.54 GB/s |
| inbox | 1000 | 1.83 ms | 1.91 ms | 3.87 ms | 1.36 ms | 10.76 ms | 0.57 GB/s |
| log | 1000 | 295.0 µs | 305.3 µs | 474.7 µs | 188.9 µs | 1.60 ms | 3.55 GB/s |
| shm | 1000 | 69.7 µs | 77.9 µs | 187.2 µs | 42.1 µs | 501.7 µs | 15.05 GB/s |
| mq | 1000 | 194.2 µs | 192.3 µs | 267.6 µs | 153.1 µs | 549.9 µs | 5.40 GB/s |
| broker | 1000 | 517.2 µs | 545.2 µs | 958.5 µs | 338.0 µs | 2.06 ms | 2.03 GB/s |

## 500 MB
| method | runs | median | mean | 99th pct | min | max | speed (median) |
|---|---|---|---|---|---|---|---|
| pipe | 100 | 618.44 ms | 618.21 ms | 679.38 ms | 553.68 ms | 681.42 ms | 0.85 GB/s |
| unix | 100 | 118.12 ms | 118.06 ms | 157.42 ms | 89.06 ms | 193.07 ms | 4.44 GB/s |
| tcp | 100 | 218.35 ms | 221.63 ms | 262.67 ms | 195.60 ms | 264.09 ms | 2.40 GB/s |
| inbox | 100 | 791.72 ms | 808.13 ms | 1.14 s | 594.59 ms | 1.14 s | 0.66 GB/s |
| log | 100 | 247.41 ms | 256.75 ms | 320.79 ms | 220.24 ms | 400.71 ms | 2.12 GB/s |
| shm | 100 | 75.81 ms | 76.70 ms | 99.65 ms | 65.40 ms | 101.44 ms | 6.92 GB/s |
| mq | 100 | 137.99 ms | 140.52 ms | 233.49 ms | 117.91 ms | 245.14 ms | 3.80 GB/s |
| broker | 100 | 272.16 ms | 274.99 ms | 332.45 ms | 197.21 ms | 555.76 ms | 1.93 GB/s |

## 1 GB
| method | runs | median | mean | 99th pct | min | max | speed (median) |
|---|---|---|---|---|---|---|---|
| pipe | 100 | 1.30 s | 1.36 s | 2.75 s | 1.10 s | 3.88 s | 0.83 GB/s |
| unix | 100 | 246.66 ms | 244.85 ms | 365.87 ms | 181.84 ms | 370.14 ms | 4.35 GB/s |
| tcp | 100 | 469.56 ms | 472.70 ms | 551.16 ms | 424.54 ms | 555.35 ms | 2.29 GB/s |
| inbox | 100 | 1.72 s | 1.75 s | 2.14 s | 1.55 s | 2.38 s | 0.63 GB/s |
| log | 100 | 791.22 ms | 743.39 ms | 920.67 ms | 470.60 ms | 923.34 ms | 1.36 GB/s |
| shm | 100 | 132.69 ms | 136.98 ms | 227.66 ms | 127.87 ms | 258.12 ms | 8.09 GB/s |
| mq | 100 | 278.85 ms | 284.25 ms | 344.90 ms | 245.26 ms | 439.53 ms | 3.85 GB/s |
| broker | 100 | 579.48 ms | 593.58 ms | 770.86 ms | 443.48 ms | 1.79 s | 1.85 GB/s |

## Socket files only, 64 B to 1 MiB (extra run)

Run on 2026-12-03 at about 08:22 UTC, after `specs.sh` matched `machine.txt`. Same program and timing as above: `ipc run unix <size> 1000 <csv>`. Raw data: `results-unix-sizes-2026-12-03.csv` (method, size, run, nanoseconds). The 99th percentile here is the 990th of the 1,000 sorted times.

| size | runs | median | mean | 99th pct | min | max |
|---|---|---|---|---|---|---|
| 64 B | 1000 | 14.5 µs | 16.1 µs | 38.4 µs | 4.8 µs | 627.6 µs |
| 1 KiB | 1000 | 15.5 µs | 16.2 µs | 35.0 µs | 4.8 µs | 75.1 µs |
| 4 KiB | 1000 | 16.1 µs | 18.0 µs | 47.1 µs | 13.9 µs | 500.8 µs |
| 16 KiB | 1000 | 16.1 µs | 20.4 µs | 69.0 µs | 14.6 µs | 480.6 µs |
| 64 KiB | 1000 | 31.8 µs | 31.9 µs | 76.9 µs | 20.4 µs | 527.1 µs |
| 256 KiB | 1000 | 51.3 µs | 53.2 µs | 108.9 µs | 37.5 µs | 242.8 µs |
| 1 MiB | 1000 | 120.9 µs | 146.6 µs | 280.0 µs | 108.4 µs | 472.7 µs |

The 64 B and 1 MiB medians differ from the first run (20.0 µs and 183.8 µs). Both runs were on the same machine, so this is run-to-run variation.
