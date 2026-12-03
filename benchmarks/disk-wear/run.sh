#!/usr/bin/env bash
# How many bytes actually reach the disk for one saved message?
# Sends 1000 messages through the ipc benchmark's folder inbox (save to disk, rename, save folder, receiver reads and deletes),
# and reads the disk's own "sectors written" counter before and after. Disk: the one holding this repo.
set -e
cd "$(dirname "$0")/../ipc" && cargo build --release -q && B=$PWD/target/release/ipc && cd - >/dev/null
DISK=$(lsblk -no PKNAME "$(findmnt -no SOURCE -T "$(dirname "$0")")" | head -1); DISK=${DISK:-$(basename "$(findmnt -no SOURCE -T "$(dirname "$0")")")}
W=$(cd "$(dirname "$0")" && pwd)/work; mkdir -p "$W" && cd "$W"  # on the same disk as the repo (not /tmp, which can be RAM)
sw() { awk '{print $7}' /sys/block/$DISK/stat; }
for size in 64 1024 4096; do
  sync; sleep 2; a=$(sw); $B run inbox $size 1000 r.csv >/dev/null; sync; sleep 2; b=$(sw)
  echo "inbox $size B x1000: disk wrote $(( (b-a)*512/1024 )) KiB total, $(( (b-a)*512/1000 )) bytes per message"
done
sync; sleep 2; a=$(sw); sleep 10; b=$(sw); echo "idle baseline, 10 s: $(( (b-a)*512/1024 )) KiB"
cd / && rm -rf "$W"
