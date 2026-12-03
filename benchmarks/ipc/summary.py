import sys, csv, statistics as st
rows = {}
for m, size, run, ns in csv.reader(open(sys.argv[1])):
    rows.setdefault((int(size), m), []).append(int(ns) / 1000)  # microseconds
names = {64: "64 B", 1024: "1 KB", 1048576: "1 MB", 524288000: "500 MB", 1073741824: "1 GB"}
order = ["pipe", "unix", "tcp", "inbox", "log", "shm", "mq", "broker"]
for size in sorted({s for s, _ in rows}):
    print(f"\n## {names[size]}")
    print("| method | runs | median | mean | 99th pct | min | max | speed (median) |")
    print("|---|---|---|---|---|---|---|---|")
    for m in order:
        v = sorted(rows.get((size, m), []))
        if not v: continue
        f = lambda us: f"{us:.1f} µs" if us < 1000 else (f"{us/1000:.2f} ms" if us < 1e6 else f"{us/1e6:.2f} s")
        med = st.median(v); p99 = v[min(len(v) - 1, int(len(v) * 0.99))]
        gbs = size / (med / 1e6) / 1e9
        print(f"| {m} | {len(v)} | {f(med)} | {f(st.mean(v))} | {f(p99)} | {f(v[0])} | {f(v[-1])} | {gbs:.2f} GB/s |")
