use std::io::{BufReader, BufWriter, Read, Write};
use std::os::unix::net::UnixStream;
use std::sync::mpsc;
use std::time::{Duration, Instant};

fn cpu_us() -> f64 {
    let mut r: libc::rusage = unsafe { std::mem::zeroed() };
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut r) };
    let t = |v: libc::timeval| v.tv_sec as f64 * 1e6 + v.tv_usec as f64;
    t(r.ru_utime) + t(r.ru_stime)
}

// paced: send `rate` msgs/s for `secs`, return CPU microseconds per message (both ends)
fn paced(kind: &str, size: usize, rate: u64, secs: u64) -> f64 {
    let total = rate * secs;
    let gap = Duration::from_nanos(1_000_000_000 / rate);
    let c0 = cpu_us();
    match kind {
        "channel" => {
            let (tx, rx) = mpsc::channel::<Vec<u8>>();
            let h = std::thread::spawn(move || { for _ in 0..total { let m = rx.recv().unwrap(); std::hint::black_box(m); } });
            let start = Instant::now();
            for i in 0..total {
                let due = start + gap * i as u32;
                while Instant::now() < due { std::thread::sleep(due - Instant::now()); }
                tx.send(vec![7u8; size]).unwrap();
            }
            h.join().unwrap();
        }
        _ => {
            let (mut a, b) = UnixStream::pair().unwrap();
            let h = std::thread::spawn(move || { let mut b = b; let mut buf = vec![0u8; size]; for _ in 0..total { b.read_exact(&mut buf).unwrap(); } });
            let start = Instant::now();
            for i in 0..total {
                let due = start + gap * i as u32;
                while Instant::now() < due { std::thread::sleep(due - Instant::now()); }
                a.write_all(&vec![7u8; size]).unwrap();
            }
            h.join().unwrap();
        }
    }
    (cpu_us() - c0) / total as f64
}

// flat out: how many msgs/s max, one at a time vs batched
fn flat(kind: &str, size: usize, n: u64) -> f64 {
    let s = Instant::now();
    match kind {
        "channel" => {
            let (tx, rx) = mpsc::channel::<Vec<u8>>();
            let h = std::thread::spawn(move || { for _ in 0..n { std::hint::black_box(rx.recv().unwrap()); } });
            for _ in 0..n { tx.send(vec![7u8; size]).unwrap(); }
            h.join().unwrap();
        }
        "socket" => {
            let (mut a, b) = UnixStream::pair().unwrap();
            let h = std::thread::spawn(move || { let mut b = b; let mut buf = vec![0u8; size]; for _ in 0..n { b.read_exact(&mut buf).unwrap(); } });
            for _ in 0..n { a.write_all(&vec![7u8; size]).unwrap(); }
            h.join().unwrap();
        }
        _ => { // socket, buffered (batches many messages per syscall)
            let (a, b) = UnixStream::pair().unwrap();
            let h = std::thread::spawn(move || { let mut b = BufReader::with_capacity(1 << 16, b); let mut buf = vec![0u8; size]; for _ in 0..n { b.read_exact(&mut buf).unwrap(); } });
            let mut a = BufWriter::with_capacity(1 << 16, a);
            for _ in 0..n { a.write_all(&vec![7u8; size]).unwrap(); }
            a.flush().unwrap(); drop(a);
            h.join().unwrap();
        }
    }
    n as f64 / s.elapsed().as_secs_f64()
}

fn main() {
    for size in [64usize, 4096] {
        for kind in ["channel", "socket"] {
            let v: Vec<f64> = (0..3).map(|_| paced(kind, size, 10_000, 2)).collect();
            println!("paced 10k/s, {size} B, {kind}: CPU per msg {:.2} / {:.2} / {:.2} us -> {:.1}% of one core", v[0], v[1], v[2], v[1] * 10_000.0 / 1e4);
        }
        for kind in ["channel", "socket", "socket-batched"] {
            let v: Vec<f64> = (0..3).map(|_| flat(kind, size, 500_000)).collect();
            println!("max rate, {size} B, {kind}: {:.0} / {:.0} / {:.0} msgs/s", v[0], v[1], v[2]);
        }
    }
}
