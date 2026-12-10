#!/usr/bin/env bash
# Runs all 8 communication methods at 5 sizes. Raw results go to work/results.csv.
# Needs root: raises the kernel mailbox size limit to 64 KiB for the test, then puts it back.
set -eu
cd "$(dirname "$0")" && cargo build --release -q
B=$PWD/target/release/ipc
old=$(cat /proc/sys/fs/mqueue/msgsize_max)
trap 'echo "$old" > /proc/sys/fs/mqueue/msgsize_max' EXIT
echo 65536 > /proc/sys/fs/mqueue/msgsize_max
mkdir -p work && cd work && rm -f results.csv progress.txt errors.txt
for sr in 64:1000 1024:1000 1048576:1000 524288000:100 1073741824:100; do
  size=${sr%%:*}; runs=${sr##*:}
  for m in pipe unix tcp inbox log shm mq broker; do
    s=$(date +%s)
    timeout 3600 $B run $m $size $runs results.csv >/dev/null 2>>errors.txt || echo "FAIL $m $size" >> progress.txt
    echo "$m $size $runs done in $(( $(date +%s) - s )) s" >> progress.txt
  done
done
if grep -q '^FAIL' progress.txt; then echo "DONE WITH FAILURES" >> progress.txt; exit 1; fi
echo ALL DONE >> progress.txt
