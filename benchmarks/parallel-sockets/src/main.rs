//! Do several socket-file pairs slow each other down?
//!
//! `run <pairs> <MiB per pair> <rounds>` starts <pairs> receiver processes and <pairs> sender
//! processes. Each sender streams <MiB per pair> to its own receiver over its own socket file,
//! in 1 MiB writes. All senders start at the same moment. A sender's time runs from its first
//! write until its receiver says "got it all" (1 byte back).
//! Per pair speed = its bytes / its time. Combined speed = all bytes / the slowest pair's time.
//!
//! Mode `stream` (default) reuses one 1 MiB buffer on each side, so the data mostly stays in CPU cache.
//! Mode `whole` sends one message the full size from a filled buffer, and the receiver reads it into
//! its own filled buffer of the full size, as the ipc benchmark does. That data goes through RAM.
//! Mode `ping` sends one message of <chunk> bytes, waits for a 1-byte reply, then sends the next.
//! An optional last argument sets <chunk> in bytes for `stream` and `ping` (default 1 MiB).

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::Instant;

const CHUNK: usize = 1 << 20;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    match a[1].as_str() {
        "recv" => recv(&a[2], a[3].parse().unwrap(), &a[4], a[5].parse().unwrap()),
        "send" => send(&a[2], a[3].parse().unwrap(), &a[4], a[5].parse().unwrap()),
        "run" => run(
            a[2].parse().unwrap(),
            a[3].parse().unwrap(),
            a[4].parse().unwrap(),
            a.get(5).map(String::as_str).unwrap_or("stream"),
            a.get(6).map(|c| c.parse().unwrap()).unwrap_or(CHUNK),
        ),
        _ => panic!("use: run <pairs> <MiB per pair> <rounds> [stream|whole|ping] [chunk bytes]"),
    }
}

fn recv(path: &str, total: u64, mode: &str, chunk: usize) {
    let _ = std::fs::remove_file(path);
    let l = UnixListener::bind(path).unwrap();
    let mut whole = if mode == "whole" { vec![1u8; total as usize] } else { vec![] };
    println!("ready");
    std::io::stdout().flush().unwrap();
    let (mut s, _) = l.accept().unwrap();
    if mode == "whole" {
        s.read_exact(&mut whole).unwrap();
        s.write_all(&[1]).unwrap();
        return;
    }
    let mut buf = vec![0u8; chunk];
    let mut got = 0u64;
    if mode == "ping" {
        while got < total {
            s.read_exact(&mut buf).unwrap();
            s.write_all(&[1]).unwrap();
            got += chunk as u64;
        }
        return;
    }
    while got < total {
        let n = s.read(&mut buf).unwrap();
        assert!(n > 0, "sender closed early");
        got += n as u64;
    }
    s.write_all(&[1]).unwrap();
}

fn send(path: &str, total: u64, mode: &str, chunk: usize) {
    let mut s = UnixStream::connect(path).unwrap();
    let buf = vec![7u8; if mode == "whole" { total as usize } else { chunk }];
    println!("ready");
    std::io::stdout().flush().unwrap();
    let mut go = String::new();
    std::io::stdin().read_line(&mut go).unwrap();
    let t = Instant::now();
    let mut sent = 0u64;
    let step = buf.len() as u64;
    if mode == "ping" {
        let mut reply = [0u8; 1];
        while sent < total {
            s.write_all(&buf).unwrap();
            s.read_exact(&mut reply).unwrap();
            sent += step;
        }
        println!("{}", t.elapsed().as_nanos());
        return;
    }
    while sent < total {
        let n = (total - sent).min(step) as usize;
        s.write_all(&buf[..n]).unwrap();
        sent += n as u64;
    }
    let mut ack = [0u8; 1];
    s.read_exact(&mut ack).unwrap();
    println!("{}", t.elapsed().as_nanos());
}

fn spawn(args: &[String]) -> (Child, BufReader<ChildStdout>, ChildStdin) {
    let mut c = Command::new(std::env::current_exe().unwrap())
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let out = BufReader::new(c.stdout.take().unwrap());
    let inp = c.stdin.take().unwrap();
    (c, out, inp)
}

fn line(r: &mut BufReader<ChildStdout>) -> String {
    let mut s = String::new();
    r.read_line(&mut s).unwrap();
    s.trim().to_string()
}

fn median(v: &mut [f64]) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let n = v.len();
    if n % 2 == 1 { v[n / 2] } else { (v[n / 2 - 1] + v[n / 2]) / 2.0 }
}

fn run(pairs: usize, mib: u64, rounds: usize, mode: &str, chunk: usize) {
    let total = mib * CHUNK as u64;
    assert_eq!(total % chunk as u64, 0, "MiB per pair must be a whole number of chunks");
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("work");
    std::fs::create_dir_all(&dir).unwrap();
    let (mut per_pair_all, mut combined_all, mut slowest_all, mut fastest_all) = (vec![], vec![], vec![], vec![]);
    for _ in 0..rounds {
        let mut recvs = vec![];
        let mut sends = vec![];
        for i in 0..pairs {
            let p = dir.join(format!("p{i}.sock")).to_string_lossy().to_string();
            let mut r = spawn(&["recv".into(), p.clone(), total.to_string(), mode.into(), chunk.to_string()]);
            assert_eq!(line(&mut r.1), "ready");
            let mut s = spawn(&["send".into(), p, total.to_string(), mode.into(), chunk.to_string()]);
            assert_eq!(line(&mut s.1), "ready");
            recvs.push(r);
            sends.push(s);
        }
        for s in sends.iter_mut() {
            s.2.write_all(b"go\n").unwrap();
        }
        for s in sends.iter_mut() {
            s.2.flush().unwrap();
        }
        let mut speeds = vec![];
        let mut worst = 0f64;
        for s in sends.iter_mut() {
            let ns: f64 = line(&mut s.1).parse().unwrap();
            worst = worst.max(ns);
            speeds.push(total as f64 / ns); // bytes per ns = GB/s
        }
        for (mut c, _, _) in sends.into_iter().chain(recvs) {
            c.wait().unwrap();
        }
        let fast = speeds.iter().cloned().fold(0.0, f64::max);
        let slow = speeds.iter().cloned().fold(f64::MAX, f64::min);
        per_pair_all.push(median(&mut speeds));
        combined_all.push(pairs as f64 * total as f64 / worst);
        slowest_all.push(slow);
        fastest_all.push(fast);
    }
    println!(
        "| {mode} | {chunk} B | {pairs} | {mib} MiB | {rounds} | {:.2} GB/s | {:.2} GB/s | {:.2} GB/s | {:.2} GB/s |",
        median(&mut per_pair_all),
        median(&mut slowest_all),
        median(&mut fastest_all),
        median(&mut combined_all)
    );
}
