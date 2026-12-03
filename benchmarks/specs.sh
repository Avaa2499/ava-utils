#!/usr/bin/env bash
# Prints this machine's full specs in a fixed order.
# Only values that stay the same while the machine runs (no free memory, no current clock speed),
# so the same machine always prints identical output.
set -u
NA="not exposed"
lsc() { lscpu | sed -n "s/^$1:[[:space:]]*//p"; }
or_na() { if [ -n "${1:-}" ]; then echo "$1"; else echo "$NA"; fi; }
mhz() { [ -n "${1:-}" ] && awk -v k="$1" 'BEGIN { printf "%.2f GHz", k / 1000000 }'; }

echo "== CPU"
echo "model: $(or_na "$(lsc 'Model name')")"
echo "vendor: $(or_na "$(lsc 'Vendor ID')")"
echo "family / model / stepping: $(lsc 'CPU family') / $(lsc 'Model') / $(lsc 'Stepping')"
echo "microcode: $(or_na "$(grep -m1 '^microcode' /proc/cpuinfo | cut -d: -f2 | xargs)")"
echo "sockets: $(lsc 'Socket(s)')"
echo "cores per socket: $(lsc 'Core(s) per socket')"
echo "threads per core: $(lsc 'Thread(s) per core')"
echo "logical CPUs: $(lsc 'CPU(s)')"
F=/sys/devices/system/cpu/cpu0/cpufreq
base=$(cat $F/base_frequency 2>/dev/null)
echo "base clock (from model name): $(or_na "$(lsc 'Model name' | grep -o '[0-9.]*GHz')")"
echo "base clock (from firmware): $(or_na "$(mhz "$base")")"
echo "max boost clock: $(or_na "$(mhz "$(cat $F/cpuinfo_max_freq 2>/dev/null)")")"
echo "min clock: $(or_na "$(mhz "$(cat $F/cpuinfo_min_freq 2>/dev/null)")")"
echo "bogomips: $(or_na "$(lsc 'BogoMIPS')")"
flags=$(lsc 'Flags')
echo "instruction set flags: $(echo "$flags" | wc -w) flags, sha256 $(echo "$flags" | sha256sum | cut -c1-16)"
echo "avx-512: $(echo "$flags" | grep -qw avx512f && echo yes || echo no)"
echo "hypervisor: $(lsc 'Hypervisor vendor' | grep . || echo "none (bare metal)")"
echo "NUMA nodes: $(lsc 'NUMA node(s)')"

echo "== CPU caches (totals)"
for c in L1d L1i L2 L3 L4; do v=$(lsc "$c cache"); [ -n "$v" ] && echo "$c: $v"; done
echo "== CPU caches (each cache seen by CPU 0)"
for d in /sys/devices/system/cpu/cpu0/cache/index*; do
  echo "L$(cat $d/level) $(cat $d/type): $(cat $d/size), $(cat $d/ways_of_associativity 2>/dev/null || echo ?)-way, $(cat $d/coherency_line_size)-byte lines, shared by CPUs $(cat $d/shared_cpu_list)"
done

echo "== Memory"
echo "total: $(awk '/^MemTotal/ { print $2 " kB" }' /proc/meminfo)"
echo "swap: $(awk '/^SwapTotal/ { print $2 " kB" }' /proc/meminfo)"
echo "huge page size: $(awk '/^Hugepagesize/ { print $2 " kB" }' /proc/meminfo)"
if [ "$(id -u)" = 0 ] && command -v dmidecode >/dev/null && dmidecode -t memory >/dev/null 2>&1; then
  dmidecode -t memory | awk -F': ' '/^\tSize: [0-9]/ { n++ } /^\t(Type|Speed|Configured Memory Speed|Form Factor|Manufacturer|Part Number): / { k[$1": "$2]++ } END { print "modules installed: " n; for (x in k) print substr(x, 2) }' | sort
else
  echo "modules / type / rated speed / configured speed: $NA (needs root and DMI tables; none here)"
fi

echo "== GPU"
gpus=0
for d in /sys/bus/pci/devices/*; do
  case $(cat $d/class) in 0x03*)
    gpus=$((gpus + 1))
    echo "PCI $(basename $d): vendor $(cat $d/vendor) device $(cat $d/device), driver $(basename "$(readlink $d/driver 2>/dev/null)" 2>/dev/null || echo none)";;
  esac
done
command -v nvidia-smi >/dev/null && nvidia-smi --query-gpu=name,memory.total,clocks.max.graphics,clocks.max.memory --format=csv,noheader
[ $gpus = 0 ] && echo "none found"

echo "== Disk holding this repo"
src=$(findmnt -no SOURCE -T "$(dirname "$0")")
dev=$(basename "$src"); disk=$(lsblk -no PKNAME "$src" 2>/dev/null | head -1); disk=${disk:-$dev}
echo "device: /dev/$disk"
echo "filesystem: $(findmnt -no FSTYPE -T "$(dirname "$0")")"
echo "size: $(lsblk -dno SIZE /dev/$disk | xargs)"
echo "model: $(or_na "$(cat /sys/block/$disk/device/model 2>/dev/null | xargs)")"
echo "reported rotational: $(cat /sys/block/$disk/queue/rotational)"
echo "I/O scheduler: $(grep -o '\[[^]]*\]' /sys/block/$disk/queue/scheduler | tr -d '[]')"

echo "== System"
echo "OS: $(. /etc/os-release && echo "$PRETTY_NAME")"
echo "kernel: $(uname -r)"
echo "rustc: $(rustc -V 2>/dev/null || echo "not installed")"
echo "cargo: $(cargo -V 2>/dev/null || echo "not installed")"
