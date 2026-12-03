#!/usr/bin/env bash
# Does starting a process get faster if the program file sits in RAM instead of on disk?
# Runs process-vs-thread's "process start" test 3 times from the disk, then 3 times from a copy in /dev/shm (RAM).
set -e
cd "$(dirname "$0")/../process-vs-thread" && cargo build --release -q && cd - >/dev/null
BIN=$(dirname "$0")/../process-vs-thread/target/release/process-vs-thread
cp "$BIN" /dev/shm/pvt_ram
for p in "$BIN" /dev/shm/pvt_ram; do
  echo "== from $( [ "$p" = /dev/shm/pvt_ram ] && echo "RAM (/dev/shm)" || echo disk)"
  for i in 1 2 3; do "$p" 2>/dev/null | grep "process start"; done
done
rm -f /dev/shm/pvt_ram
