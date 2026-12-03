# Benchmarks

Every benchmark runs on Claude's cloud machine, so all results compare like with like.

## Rule: check the machine before every benchmark

1. From the repo root, run:

   ```bash
   bash benchmarks/specs.sh | diff benchmarks/machine.txt -
   ```

2. No output: the machine is identical. Run the benchmark.
3. Any output: the machine is different. **Stop. Report the difference to Ava immediately, and wait for her answer before running any benchmark.**

Never update `machine.txt` without Ava's go-ahead.

## Files

- `specs.sh`: prints the machine's full specs (CPU, clocks, every cache, memory, GPU, disk, OS, kernel, Rust version) in a fixed order. It only prints values that don't change while the machine runs, so the same machine always gives identical output. Anything the machine doesn't expose is printed as "not exposed".
- `machine.txt`: the expected output, from the machine benchmarks run on.

## Results

Each benchmark has its own folder with the code and a `RESULTS.md`.

- `process-vs-thread/`: start-up, idle memory, round trips, panic containment
- `message-rate/`: CPU per message at 10,000 a second, and the most messages per second
- `wakeup/`: sleeping vs spinning receiver
- `run-once/`: cost of starting a crate for every job
- `disk-vs-ram/`: does a program in RAM start faster than one on disk
- `ipc/`: the communication methods at 64 B to 1 GB
- `disk-wear/`: bytes that reach the disk per saved message
- `parallel-sockets/`: do several socket pairs slow each other down
