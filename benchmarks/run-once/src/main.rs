use std::process::Command;
use std::time::Instant;
fn cpu(who: i32) -> f64 { let mut r: libc::rusage = unsafe { std::mem::zeroed() }; unsafe { libc::getrusage(who, &mut r) }; let t = |v: libc::timeval| v.tv_sec as f64 * 1e6 + v.tv_usec as f64; t(r.ru_utime) + t(r.ru_stime) }
fn main() {
    if std::env::args().nth(1).as_deref() == Some("job") { return; } // run-once crate: start, do nothing, exit
    let me = std::env::current_exe().unwrap();
    let n = 2000;
    let (s0, c0, w) = (cpu(libc::RUSAGE_SELF), cpu(libc::RUSAGE_CHILDREN), Instant::now());
    for _ in 0..n { Command::new(&me).arg("job").status().unwrap(); }
    let wall = w.elapsed().as_secs_f64() * 1e6 / n as f64;
    let parent = (cpu(libc::RUSAGE_SELF) - s0) / n as f64;
    let child = (cpu(libc::RUSAGE_CHILDREN) - c0) / n as f64;
    println!("per run-once job: wall {wall:.0} us, CPU {:.0} us (starter {parent:.0} + crate {child:.0})", parent + child);
}
