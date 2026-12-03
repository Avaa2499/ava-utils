# Disk wear: bytes written per saved message

How many bytes actually reach the disk when one small message is saved properly (folder inbox: write, fsync, rename, fsync the folder; the receiver reads and deletes it). Measured with the disk's own "sectors written" counter around 1,000 messages.

## Results

Machine: matches `../machine.txt` (checked with the rule before running), kernel `6.18.44-fc-v1157`. Date: 2026-12-03.

```
inbox 64 B x1000: disk wrote 20072 KiB total, 20553 bytes per message
inbox 1024 B x1000: disk wrote 20072 KiB total, 20553 bytes per message
inbox 4096 B x1000: disk wrote 20088 KiB total, 20570 bytes per message
idle baseline, 10 s: 8 KiB
```

About 20 KB reaches the disk per message whether the message is 64 B or 4 KB: the file system's journal and folder updates cost far more than the message itself.

This is what this virtual machine's disk counted. A real SSD's own controller can write more internally (inferred; not measured).
