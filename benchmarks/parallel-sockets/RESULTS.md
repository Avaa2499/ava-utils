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
