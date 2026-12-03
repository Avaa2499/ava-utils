use std::sync::mpsc;
use std::time::{Duration, Instant};
// one-way latency: sender stamps Instant, receiver measures arrival delay. paced 10k/s, 2 s.
fn run(spin: bool) -> (f64, f64) {
    let (tx, rx) = mpsc::channel::<Instant>();
    let h = std::thread::spawn(move || {
        let mut lat = vec![];
        loop {
            let m = if spin { loop { match rx.try_recv() { Ok(m) => break Some(m), Err(mpsc::TryRecvError::Empty) => std::hint::spin_loop(), Err(_) => break None } } } else { rx.recv().ok() };
            match m { Some(t) => lat.push(t.elapsed().as_secs_f64() * 1e6), None => break }
        }
        lat.sort_by(|a, b| a.partial_cmp(b).unwrap());
        (lat[lat.len() / 2], lat[lat.len() * 99 / 100])
    });
    let gap = Duration::from_micros(100);
    let start = Instant::now();
    for i in 0..20_000u32 {
        let due = start + gap * i;
        while Instant::now() < due { std::hint::spin_loop(); } // sender spins so its timer cost doesn't count
        tx.send(Instant::now()).unwrap();
    }
    drop(tx);
    h.join().unwrap()
}
fn main() {
    for spin in [false, true] { for _ in 0..3 { let (m, p) = run(spin); println!("{}: median {:.2} us, 99th pct {:.2} us", if spin { "receiver spins" } else { "receiver sleeps" }, m, p); } }
}
