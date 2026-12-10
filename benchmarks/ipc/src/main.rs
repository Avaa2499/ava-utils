// One-way delivery time between two separate processes, one message at a time.
// Timer: CLOCK_MONOTONIC (system-wide). t0 = sender starts sending. t1 = receiver holds the whole message.
// The receiver reports t1 back over a separate "ack" pipe, outside the timed part, so the sender knows when to send the next one.
use std::ffi::CString;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::fs::FileExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::process::Command;

const CHUNK_MAX: usize = 64 << 10; // kernel mailbox: 10 x 64 KiB fits the 800 KB per-user queue limit (can't be raised in this container)

fn now() -> u64 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    ts.tv_sec as u64 * 1_000_000_000 + ts.tv_nsec as u64
}
fn fdfile(fd: RawFd) -> File { unsafe { File::from_raw_fd(fd) } }
fn put(f: &mut impl Write, v: u64) { f.write_all(&v.to_le_bytes()).unwrap(); }
fn get(f: &mut impl Read) -> u64 { let mut b = [0u8; 8]; f.read_exact(&mut b).unwrap(); u64::from_le_bytes(b) }
fn pattern(n: usize) -> Vec<u8> { (0..n).map(|i| (i % 251) as u8).collect() }
fn touched(n: usize) -> Vec<u8> { vec![1u8; n] }
fn check(b: &[u8]) { for (i, &x) in b.iter().enumerate() { assert_eq!(x, (i % 251) as u8, "corrupt byte {i}"); } }
fn pipe() -> (RawFd, RawFd) { let mut p = [0; 2]; assert_eq!(unsafe { libc::pipe(p.as_mut_ptr()) }, 0); (p[0], p[1]) }
fn cstr(s: &str) -> CString { CString::new(s).unwrap() }

// ---------- stream methods (pipe, unix, tcp, broker): 8-byte length, then payload ----------
fn stream_recv(s: &mut impl Read, buf: &mut [u8], ack: &mut File, runs: usize) {
    for i in 0..runs {
        let n = get(s) as usize;
        s.read_exact(&mut buf[..n]).unwrap();
        let t = now();
        if i == 0 { check(&buf[..n]); }
        put(ack, t);
    }
}
fn stream_send(s: &mut impl Write, p: &[u8], ack: &mut File, runs: usize) -> Vec<u64> {
    (0..runs).map(|_| { let t0 = now(); put(s, p.len() as u64); s.write_all(p).unwrap(); get(ack) - t0 }).collect()
}

fn inotify(path: &str, mask: u32) -> RawFd {
    let fd = unsafe { libc::inotify_init1(libc::IN_NONBLOCK) };
    assert!(unsafe { libc::inotify_add_watch(fd, cstr(path).as_ptr(), mask) } >= 0);
    fd
}
fn wait_fd(fd: RawFd) { let mut p = libc::pollfd { fd, events: libc::POLLIN, revents: 0 }; unsafe { libc::poll(&mut p, 1, -1) }; }
fn read_events(fd: RawFd, out: &mut [u8]) -> isize { unsafe { libc::read(fd, out.as_mut_ptr() as _, out.len()) } }

fn recv(m: &str, size: usize, runs: usize, ackw: RawFd, rstr: RawFd, datr: RawFd) {
    let mut ack = fdfile(ackw); let mut rst = fdfile(rstr); let mut dat = fdfile(datr);
    let mut buf = if m == "shm" { vec![] } else { touched(size) };
    match m {
        "pipe" => { put(&mut ack, 0); stream_recv(&mut dat, &mut buf, &mut ack, runs) }
        "unix" => { let l = UnixListener::bind("u.sock").unwrap(); put(&mut ack, 0); let (mut s, _) = l.accept().unwrap(); stream_recv(&mut s, &mut buf, &mut ack, runs) }
        "tcp" => {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            put(&mut ack, l.local_addr().unwrap().port() as u64);
            let (mut s, _) = l.accept().unwrap(); s.set_nodelay(true).unwrap();
            stream_recv(&mut s, &mut buf, &mut ack, runs)
        }
        "broker" => { let mut s = UnixStream::connect("b.sock").unwrap(); s.write_all(b"S").unwrap(); put(&mut ack, 0); stream_recv(&mut s, &mut buf, &mut ack, runs) }
        "inbox" => {
            let ino = inotify("inbox/new", libc::IN_MOVED_TO);
            put(&mut ack, 0);
            let mut ev = vec![0u8; 65536];
            let mut done = 0;
            while done < runs {
                wait_fd(ino);
                let n = read_events(ino, &mut ev);
                if n <= 0 { continue; }
                let mut o = 0usize;
                while o < n as usize {
                    let len = u32::from_ne_bytes(ev[o + 12..o + 16].try_into().unwrap()) as usize;
                    let name = std::str::from_utf8(&ev[o + 16..o + 16 + len]).unwrap().trim_end_matches('\0').to_string();
                    o += 16 + len;
                    let path = format!("inbox/new/{name}");
                    let mut f = File::open(&path).unwrap();
                    let l = f.metadata().unwrap().len() as usize;
                    f.read_exact(&mut buf[..l]).unwrap();
                    let t = now();
                    fs::remove_file(&path).unwrap();
                    if done == 0 { check(&buf[..l]); }
                    put(&mut ack, t); done += 1;
                }
            }
        }
        "log" => {
            let f = File::open("log").unwrap();
            let ino = inotify("log", libc::IN_MODIFY);
            put(&mut ack, 0);
            let mut ev = vec![0u8; 65536];
            let mut hdr = [0u8; 8];
            let mut off = 0u64;
            for i in 0..runs {
                let need = 8 + size; let mut got = 0usize;
                loop {
                    // read whatever is there first, then wait for a change (no missed wake-ups)
                    loop {
                        let r = if got < 8 { f.read_at(&mut hdr[got..], off).unwrap() } else { f.read_at(&mut buf[got - 8..size], off).unwrap() };
                        if r == 0 { break; }
                        off += r as u64; got += r;
                        if got == need { break; }
                    }
                    if got == need { break; }
                    wait_fd(ino); read_events(ino, &mut ev);
                }
                let t = now();
                if i == 0 { check(&buf[..size]); }
                put(&mut ack, t);
                get(&mut rst); // sender has emptied the log
                off = 0;
                while read_events(ino, &mut ev) > 0 {}
            }
        }
        "shm" => {
            let f = OpenOptions::new().read(true).open("/dev/shm/ipcb").unwrap();
            let len = f.metadata().unwrap().len() as usize;
            let p = unsafe { libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ, libc::MAP_SHARED, f.as_raw_fd(), 0) };
            let map = unsafe { std::slice::from_raw_parts(p as *const u8, len) };
            put(&mut ack, 0);
            for i in 0..runs {
                let n = get(&mut dat) as usize; // "new data is here" signal
                let t = now();
                if i == 0 { check(&map[..n]); }
                put(&mut ack, t);
            }
        }
        "mq" => {
            let chunk = size.min(CHUNK_MAX);
            let mut attr: libc::mq_attr = unsafe { std::mem::zeroed() };
            attr.mq_maxmsg = 10; attr.mq_msgsize = chunk as _;
            let q = unsafe { libc::mq_open(cstr("/ipcb").as_ptr(), libc::O_CREAT | libc::O_RDONLY, 0o600 as libc::mode_t, &mut attr as *mut libc::mq_attr) };
            assert!(q >= 0, "mq_open: {}", std::io::Error::last_os_error());
            put(&mut ack, 0);
            let mut tail = vec![0u8; chunk];
            for i in 0..runs {
                let mut got = 0;
                while got < size {
                    let n = if size - got >= chunk {
                        unsafe { libc::mq_receive(q, buf[got..].as_mut_ptr() as _, chunk, std::ptr::null_mut()) }
                    } else {
                        let n = unsafe { libc::mq_receive(q, tail.as_mut_ptr() as _, chunk, std::ptr::null_mut()) };
                        buf[got..got + n as usize].copy_from_slice(&tail[..n as usize]); n
                    };
                    assert!(n > 0); got += n as usize;
                }
                let t = now();
                if i == 0 { check(&buf[..size]); }
                put(&mut ack, t);
            }
        }
        _ => panic!("unknown method"),
    }
}

fn send(m: &str, size: usize, runs: usize, ackr: RawFd, rstw: RawFd, datw: RawFd) -> Vec<u64> {
    let mut ack = fdfile(ackr); let mut rst = fdfile(rstw); let mut dat = fdfile(datw);
    let ready = get(&mut ack); // receiver is listening
    let p = pattern(size);
    match m {
        "pipe" => stream_send(&mut dat, &p, &mut ack, runs),
        "unix" => { let mut s = UnixStream::connect("u.sock").unwrap(); stream_send(&mut s, &p, &mut ack, runs) }
        "tcp" => { let mut s = TcpStream::connect(("127.0.0.1", ready as u16)).unwrap(); s.set_nodelay(true).unwrap(); stream_send(&mut s, &p, &mut ack, runs) }
        "broker" => { let mut s = UnixStream::connect("b.sock").unwrap(); s.write_all(b"P").unwrap(); stream_send(&mut s, &p, &mut ack, runs) }
        "inbox" => {
            let dir = File::open("inbox/new").unwrap();
            (0..runs).map(|i| {
                let t0 = now();
                let tmp = format!("inbox/tmp/m{i}");
                let mut f = File::create(&tmp).unwrap();
                f.write_all(&p).unwrap(); f.sync_data().unwrap(); drop(f); // saved to disk
                fs::rename(&tmp, format!("inbox/new/m{i}")).unwrap();     // appears in the inbox all at once
                dir.sync_all().unwrap();
                get(&mut ack) - t0
            }).collect()
        }
        "log" => {
            let mut f = OpenOptions::new().append(true).open("log").unwrap();
            (0..runs).map(|_| {
                let t0 = now();
                put(&mut f, size as u64); f.write_all(&p).unwrap(); f.sync_data().unwrap();
                let d = get(&mut ack) - t0;
                f.set_len(0).unwrap(); put(&mut rst, 0); // clean-up, outside the timed part
                d
            }).collect()
        }
        "shm" => {
            let f = OpenOptions::new().read(true).write(true).open("/dev/shm/ipcb").unwrap();
            let len = f.metadata().unwrap().len() as usize;
            let ptr = unsafe { libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_SHARED, f.as_raw_fd(), 0) };
            let map = unsafe { std::slice::from_raw_parts_mut(ptr as *mut u8, len) };
            map[..size].copy_from_slice(&p); // pre-touch the shared pages once, outside the timed part
            (0..runs).map(|_| { let t0 = now(); map[..size].copy_from_slice(&p); put(&mut dat, size as u64); get(&mut ack) - t0 }).collect()
        }
        "mq" => {
            let chunk = size.min(CHUNK_MAX);
            let q = unsafe { libc::mq_open(cstr("/ipcb").as_ptr(), libc::O_WRONLY) };
            assert!(q >= 0);
            (0..runs).map(|_| {
                let t0 = now();
                for c in p.chunks(chunk) { assert_eq!(unsafe { libc::mq_send(q, c.as_ptr() as _, c.len(), 0) }, 0); }
                get(&mut ack) - t0
            }).collect()
        }
        _ => panic!(),
    }
}

fn broker(size: usize) {
    let l = UnixListener::bind("b.sock").unwrap();
    let (mut sub, mut publ) = (None, None);
    for _ in 0..2 {
        let (mut s, _) = l.accept().unwrap();
        let mut r = [0u8; 1]; s.read_exact(&mut r).unwrap();
        if r[0] == b'S' { sub = Some(s) } else { publ = Some(s) }
    }
    let (mut sub, mut publ) = (sub.unwrap(), publ.unwrap());
    let mut buf = touched(size);
    loop { // store the whole message, then forward it
        let mut h = [0u8; 8];
        if publ.read_exact(&mut h).is_err() { break; }
        let n = u64::from_le_bytes(h) as usize;
        publ.read_exact(&mut buf[..n]).unwrap();
        sub.write_all(&h).unwrap(); sub.write_all(&buf[..n]).unwrap();
    }
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let me = std::env::current_exe().unwrap();
    let num = |i: usize| a[i].parse::<usize>().unwrap();
    match a[1].as_str() {
        "recv" => recv(&a[2], num(3), num(4), num(5) as _, num(6) as _, num(7) as _),
        "broker" => broker(num(2)),
        "send" => {
            let v = send(&a[2], num(3), num(4), num(5) as _, num(6) as _, num(7) as _);
            let mut out = OpenOptions::new().create(true).append(true).open(&a[8]).unwrap();
            let s: String = v.iter().enumerate().map(|(i, d)| format!("{},{},{},{}\n", a[2], a[3], i, d)).collect();
            out.write_all(s.as_bytes()).unwrap();
        }
        "run" => { // run <method> <size> <runs> <out.csv>
            let (m, size, runs) = (a[2].as_str(), num(3), num(4));
            if std::path::Path::new("Cargo.toml").exists() || std::path::Path::new(".git").exists() {
                panic!("run deletes inbox, log, u.sock and b.sock in the current folder: run it in a scratch folder like work/");
            }
            let _ = fs::remove_dir_all("inbox"); fs::create_dir_all("inbox/tmp").unwrap(); fs::create_dir_all("inbox/new").unwrap();
            let _ = fs::remove_file("u.sock"); let _ = fs::remove_file("b.sock");
            File::create("log").unwrap();
            if m == "shm" { let f = File::create("/dev/shm/ipcb").unwrap(); f.set_len(size.max(4096) as u64).unwrap(); }
            unsafe { libc::mq_unlink(cstr("/ipcb").as_ptr()); }
            let lim = libc::rlimit { rlim_cur: libc::RLIM_INFINITY, rlim_max: libc::RLIM_INFINITY };
            unsafe { libc::setrlimit(libc::RLIMIT_MSGQUEUE, &lim) };
            let (ack_r, ack_w) = pipe(); let (rst_r, rst_w) = pipe(); let (dat_r, dat_w) = pipe();
            let mut b = None;
            if m == "broker" {
                b = Some(Command::new(&me).args(["broker", &size.to_string()]).spawn().unwrap());
                while !std::path::Path::new("b.sock").exists() { std::thread::sleep(std::time::Duration::from_millis(1)); }
            }
            let ids = [ack_w, rst_r, dat_r].map(|x| x.to_string());
            let mut r = Command::new(&me).args(["recv", m, &a[3], &a[4], &ids[0], &ids[1], &ids[2]]).spawn().unwrap();
            let ids = [ack_r, rst_w, dat_w].map(|x| x.to_string());
            let mut s = Command::new(&me).args(["send", m, &a[3], &a[4], &ids[0], &ids[1], &ids[2], &a[5]]).spawn().unwrap();
            // watchdog: if the receiver dies, stop the sender instead of hanging
            loop {
                if let Some(st) = s.try_wait().unwrap() { assert!(st.success(), "sender failed"); break; }
                if let Some(st) = r.try_wait().unwrap() { if !st.success() { let _ = s.kill(); panic!("receiver failed"); } }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            if let Some(mut b) = b { let _ = b.kill(); let _ = b.wait(); }
            let _ = r.kill(); let _ = r.wait();
            let _ = fs::remove_file("/dev/shm/ipcb"); let _ = fs::remove_dir_all("inbox"); let _ = fs::remove_file("log");
            unsafe { libc::mq_unlink(cstr("/ipcb").as_ptr()); }
        }
        _ => panic!("usage"),
    }
}
