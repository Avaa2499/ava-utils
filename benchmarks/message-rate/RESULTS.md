# Message rate

CPU cost per message when sending 10,000 messages a second (paced), and the most messages per second possible (flat out), for a thread channel vs a Unix socket, one message per write vs batched. Three runs per line.

## Current results

Machine: matches `../machine.txt` (checked with the rule before running), kernel `6.18.44-fc-v1157`. Date: 2026-12-03.

```
paced 10k/s, 64 B, channel: CPU per msg 26.06 / 26.30 / 25.66 us -> 26.3% of one core
paced 10k/s, 64 B, socket: CPU per msg 26.10 / 27.77 / 26.73 us -> 27.8% of one core
max rate, 64 B, channel: 2714696 / 2154681 / 2257893 msgs/s
max rate, 64 B, socket: 1063983 / 862416 / 1015642 msgs/s
max rate, 64 B, socket-batched: 14946919 / 23272986 / 29189703 msgs/s
paced 10k/s, 4096 B, channel: CPU per msg 27.34 / 27.55 / 27.08 us -> 27.5% of one core
paced 10k/s, 4096 B, socket: CPU per msg 28.32 / 28.79 / 28.34 us -> 28.8% of one core
max rate, 4096 B, channel: 775870 / 615018 / 704771 msgs/s
max rate, 4096 B, socket: 406147 / 494893 / 477166 msgs/s
max rate, 4096 B, socket-batched: 876022 / 1001153 / 1042698 msgs/s
```

## Earlier results (different machine setup)

Earlier run (2026-12-02, before the rule existed): kernel `6.18.44-fc-v1098`, RAM total 16,473,200 kB. Same CPU model and caches were reported, but microcode and flags were not recorded. Kept for comparison only.

```
paced 10k/s, 64 B, channel: CPU per msg 28.10 / 27.64 / 29.09 us
paced 10k/s, 64 B, socket: CPU per msg 28.48 / 26.01 / 27.07 us
max rate, 64 B, channel: 2666392 / 2691840 / 3069246 msgs/s
max rate, 64 B, socket: 1221830 / 1160200 / 1174264 msgs/s
max rate, 64 B, socket-batched: 29500960 / 31144108 / 30941578 msgs/s
paced 10k/s, 4096 B, channel: CPU per msg 25.88 / 26.35 / 25.46 us
paced 10k/s, 4096 B, socket: CPU per msg 27.44 / 29.11 / 29.61 us
max rate, 4096 B, channel: 634274 / 752944 / 618398 msgs/s
max rate, 4096 B, socket: 609702 / 617768 / 594017 msgs/s
max rate, 4096 B, socket-batched: 1155912 / 1138275 / 1013777 msgs/s
```
