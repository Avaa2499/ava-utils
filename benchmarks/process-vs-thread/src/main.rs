use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

fn median(mut v: Vec<f64>) -> f64 { v.sort_by(|a, b| a.partial_cmp(b).unwrap()); v[v.len() / 2] }
fn pss_kb(pid: u32) -> u64 {
    let s = std::fs::read_to_string(format!("/proc/{pid}/smaps_rollup")).unwrap();
    s.lines().find(|l| l.starts_with("Pss:")).unwrap().split_whitespace().nth(1).unwrap().parse().unwrap()
}
fn rss_kb() -> u64 {
    let s = std::fs::read_to_string("/proc/self/status").unwrap();
    s.lines().find(|l| l.starts_with("VmRSS:")).unwrap().split_whitespace().nth(1).unwrap().parse().unwrap()
}

// idle crate: says "ready", then echoes until stdin closes
fn child() {
    let mut out = std::io::stdout();
    out.write_all(b"R").unwrap(); out.flush().unwrap();
    let mut buf = [0u8; 1];
    let _ = std::io::stdin().read(&mut buf);
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(|s| s.as_str()) == Some("child") { return child(); }
    let me = std::env::current_exe().unwrap();
    let n = 200;

    // 1. thread start (spawn until it reports ready through its mailbox)
    let mut t = vec![];
    let mut handles = vec![];
    for _ in 0..n {
        let (tx, rx) = mpsc::channel::<u8>();
        let (rtx, rrx) = mpsc::channel::<u8>();
        let s = Instant::now();
        handles.push((std::thread::spawn(move || { rtx.send(1).unwrap(); let _ = rx.recv(); }), tx));
        rrx.recv().unwrap();
        t.push(s.elapsed().as_secs_f64() * 1e6);
    }
    println!("thread start: median {:.1} us", median(t));
    drop(handles);

    // 2. process start (spawn same binary until it writes ready)
    let mut t = vec![];
    for _ in 0..n {
        let s = Instant::now();
        let mut c = Command::new(&me).arg("child").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let mut b = [0u8; 1];
        c.stdout.as_mut().unwrap().read_exact(&mut b).unwrap();
        t.push(s.elapsed().as_secs_f64() * 1e6);
        drop(c.stdin.take()); c.wait().unwrap();
    }
    println!("process start (spawn+exec): median {:.1} us", median(t));

    // 3. fork from already-running parent (zygote style, no exec)
    let mut t = vec![];
    for _ in 0..n {
        let mut fds = [0i32; 2];
        unsafe { libc::pipe(fds.as_mut_ptr()) };
        let s = Instant::now();
        let pid = unsafe { libc::fork() };
        if pid == 0 { unsafe { libc::write(fds[1], b"R".as_ptr() as _, 1); libc::_exit(0); } }
        let mut b = 0u8;
        unsafe { libc::read(fds[0], &mut b as *mut u8 as _, 1) };
        t.push(s.elapsed().as_secs_f64() * 1e6);
        unsafe { libc::waitpid(pid, std::ptr::null_mut(), 0); libc::close(fds[0]); libc::close(fds[1]); }
    }
    println!("fork from running parent: median {:.1} us", median(t));

    // 4. memory: 100 idle threads
    let before = rss_kb();
    let mut hs = vec![];
    for _ in 0..100 { let (tx, rx) = mpsc::channel::<u8>(); hs.push((std::thread::spawn(move || { let _ = rx.recv(); }), tx)); }
    std::thread::sleep(Duration::from_millis(200));
    println!("100 idle threads: +{} kB total, {:.1} kB each", rss_kb() - before, (rss_kb() - before) as f64 / 100.0);
    drop(hs);

    // 5. memory: idle processes of the same binary (PSS)
    for count in [1usize, 50] {
        let mut cs = vec![];
        for _ in 0..count {
            let mut c = Command::new(&me).arg("child").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
            let mut b = [0u8; 1]; c.stdout.as_mut().unwrap().read_exact(&mut b).unwrap(); cs.push(c);
        }
        std::thread::sleep(Duration::from_millis(200));
        let tot: u64 = cs.iter().map(|c| pss_kb(c.id())).sum();
        println!("{count} idle process(es): {:.0} kB PSS each", tot as f64 / count as f64);
        for mut c in cs { drop(c.stdin.take()); c.wait().unwrap(); }
    }

    // 6. message round trip: channel vs unix socket, small and 1 MB
    for size in [64usize, 1 << 20] {
        let iters = if size == 64 { 20000 } else { 500 };
        let (atx, arx) = mpsc::channel::<Vec<u8>>(); let (btx, brx) = mpsc::channel::<Vec<u8>>();
        let h = std::thread::spawn(move || { for _ in 0..iters { let m = arx.recv().unwrap(); btx.send(m).unwrap(); } });
        let msg = vec![7u8; size];
        let s = Instant::now();
        for _ in 0..iters { atx.send(msg.clone()).unwrap(); brx.recv().unwrap(); }
        let ch = s.elapsed().as_secs_f64() * 1e6 / iters as f64; h.join().unwrap();

        let (mut a, mut b) = UnixStream::pair().unwrap();
        let h = std::thread::spawn(move || { let mut buf = vec![0u8; size]; for _ in 0..iters { b.read_exact(&mut buf).unwrap(); b.write_all(&buf).unwrap(); } });
        let mut buf = vec![0u8; size];
        let s = Instant::now();
        for _ in 0..iters { a.write_all(&msg).unwrap(); a.read_exact(&mut buf).unwrap(); }
        let so = s.elapsed().as_secs_f64() * 1e6 / iters as f64; h.join().unwrap();
        println!("round trip {size} B: channel {ch:.2} us, unix socket {so:.2} us");
    }

    // 7. panic isolation
    let h = std::thread::spawn(|| panic!("boom"));
    println!("thread panicked: {}, process still alive", h.join().is_err());
}
