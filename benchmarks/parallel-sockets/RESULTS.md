# parallel-sockets: do several socket pairs slow each other down?

Run on 2026-12-03 at about 07:58 UTC. `bash benchmarks/specs.sh | diff benchmarks/machine.txt -` printed nothing before each run (machine identical). The machine has 4 logical CPUs.

## What is measured

- `pairs` pairs of processes run at the same time. Each pair is one sender process and one receiver process with their own socket file.
- All senders start at the same moment. A sender's time runs from its first write until its receiver sends 1 byte back ("got it all").
- **each pair (median):** the median pair's speed, as a median over the rounds.
- **slowest pair / fastest pair:** the slowest and fastest pair in each round, as a median over the rounds.
- **all pairs together:** all bytes sent / the slowest pair's time, as a median over the rounds.
- GB/s uses 10^9 bytes. MiB = 1,048,576 bytes.

Code: `src/main.rs`. Build with `cargo build --release`, then run `target/release/parallel-sockets run <pairs> <MiB per pair> <rounds> [stream|whole]`.

## Mode `whole`: one 512 MiB message per pair, through RAM

The sender sends one 512 MiB message from a filled buffer. The receiver reads it into its own filled 512 MiB buffer, as the `ipc` benchmark does. 10 rounds each.

| pairs | each pair (median) | slowest pair | fastest pair | all pairs together |
|---|---|---|---|---|
| 1 | 4.78 GB/s | 4.78 GB/s | 4.78 GB/s | 4.78 GB/s |
| 2 | 4.35 GB/s | 3.65 GB/s | 4.72 GB/s | 7.30 GB/s |
| 3 | 3.55 GB/s | 2.69 GB/s | 4.08 GB/s | 8.06 GB/s |
| 4 | 2.11 GB/s | 1.48 GB/s | 3.35 GB/s | 5.93 GB/s |
| 6 | 1.42 GB/s | 0.87 GB/s | 3.29 GB/s | 5.22 GB/s |
| 8 | 0.59 GB/s | 0.48 GB/s | 1.68 GB/s | 3.87 GB/s |

## Mode `stream`: 2048 MiB per pair, in 1 MiB writes, mostly in CPU cache

Each side reuses one 1 MiB buffer, so the data mostly stays in CPU cache. 10 rounds each.

| pairs | each pair (median) | slowest pair | fastest pair | all pairs together |
|---|---|---|---|---|
| 1 | 6.96 GB/s | 6.96 GB/s | 6.96 GB/s | 6.96 GB/s |
| 2 | 6.68 GB/s | 6.58 GB/s | 6.77 GB/s | 13.15 GB/s |
| 3 | 7.26 GB/s | 6.78 GB/s | 7.57 GB/s | 20.34 GB/s |
| 4 | 7.74 GB/s | 7.24 GB/s | 8.20 GB/s | 28.97 GB/s |
| 6 | 4.77 GB/s | 4.14 GB/s | 8.11 GB/s | 24.87 GB/s |
| 8 | 3.21 GB/s | 2.94 GB/s | 3.75 GB/s | 23.55 GB/s |

## Notes

- Measured: in `whole` mode, each pair gets slower as pairs are added, from 4.78 GB/s alone to 2.11 GB/s with 4 pairs and 0.59 GB/s with 8 pairs.
- Measured: in `stream` mode, pairs do not slow each other down up to 4 pairs. From 6 pairs on, each pair gets slower.
- Not measured, an inference: the difference between the modes is RAM. In `whole` mode every pair moves its data through the same RAM. In `stream` mode the data stays in each core's cache until there are more pairs than CPUs.
- The results are from this 4-CPU cloud machine only. A machine with more cores or faster RAM will give different numbers.

## 16 KiB messages (extra run)

Run on 2026-12-03 from 08:24 to 08:26 UTC, after `specs.sh` matched `machine.txt`. 10 rounds each.

### Mode `stream`, 16 KiB writes back to back, 1024 MiB per pair

| pairs | each pair (median) | slowest pair | fastest pair | all pairs together |
|---|---|---|---|---|
| 1 | 5.75 GB/s | 5.75 GB/s | 5.75 GB/s | 5.75 GB/s |
| 2 | 5.68 GB/s | 5.49 GB/s | 5.86 GB/s | 10.98 GB/s |
| 3 | 5.85 GB/s | 5.63 GB/s | 6.12 GB/s | 16.90 GB/s |
| 4 | 5.59 GB/s | 4.80 GB/s | 6.01 GB/s | 19.21 GB/s |
| 6 | 3.46 GB/s | 2.92 GB/s | 5.57 GB/s | 17.50 GB/s |
| 8 | 2.76 GB/s | 2.45 GB/s | 3.01 GB/s | 19.63 GB/s |
| 12 | 1.85 GB/s | 1.74 GB/s | 2.24 GB/s | 20.92 GB/s |
| 16 | 1.38 GB/s | 1.35 GB/s | 1.54 GB/s | 21.55 GB/s |
| 24 | 0.89 GB/s | 0.85 GB/s | 1.07 GB/s | 20.50 GB/s |
| 32 | 0.61 GB/s | 0.58 GB/s | 0.75 GB/s | 18.70 GB/s |

### Mode `ping`, one 16 KiB message then wait for a 1-byte reply, 128 MiB per pair (8,192 messages)

| pairs | each pair (median) | slowest pair | fastest pair | all pairs together |
|---|---|---|---|---|
| 1 | 0.49 GB/s | 0.49 GB/s | 0.49 GB/s | 0.49 GB/s |
| 2 | 0.45 GB/s | 0.44 GB/s | 0.46 GB/s | 0.88 GB/s |
| 3 | 1.59 GB/s | 1.31 GB/s | 1.95 GB/s | 3.93 GB/s |
| 4 | 1.99 GB/s | 1.35 GB/s | 2.72 GB/s | 5.38 GB/s |
| 6 | 1.62 GB/s | 1.02 GB/s | 2.56 GB/s | 6.11 GB/s |
| 8 | 1.22 GB/s | 0.96 GB/s | 1.33 GB/s | 7.71 GB/s |
| 12 | 0.76 GB/s | 0.65 GB/s | 1.11 GB/s | 7.80 GB/s |
| 16 | 0.57 GB/s | 0.52 GB/s | 0.61 GB/s | 8.36 GB/s |
| 24 | 0.36 GB/s | 0.32 GB/s | 0.45 GB/s | 7.77 GB/s |
| 32 | 0.26 GB/s | 0.24 GB/s | 0.31 GB/s | 7.79 GB/s |

### Notes

- Measured, `stream`: each pair keeps its speed up to 3 pairs. At 4 pairs the median pair drops 3% and the slowest pair 17%. From 6 pairs on, each pair is clearly slower. All pairs together stay at about 17 to 22 GB/s from 4 pairs on.
- Measured, `ping`: up to 16 pairs, each pair is at least as fast as 1 pair alone (0.49 GB/s, about 30,000 messages a second). At 24 pairs, each pair is slower. All pairs together stay at about 8 GB/s (about 500,000 messages a second) from 8 pairs on.
- Measured, `ping`: 3 to 8 pairs are each faster than 1 or 2 pairs. Not measured, an inference: with few pairs the CPUs sleep between messages and take time to wake up; with more pairs they stay awake. See `wakeup/` for the sleep cost.
- These pairs do no work between messages. A real crate does its job between messages, so it will send fewer messages than this.
