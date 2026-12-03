//! Shared test helpers. No fixed sleeps: tests wait on channels or poll a
//! condition with a timeout.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use socket_helper::{Config, Event, Timings};

/// Generous upper bound for things that should happen "at once".
pub const WAIT: Duration = Duration::from_secs(5);

/// A short, unique base folder (Unix socket paths are limited to 108 bytes).
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new() -> TempDir {
        static N: AtomicU64 = AtomicU64::new(0);
        let p = PathBuf::from(format!(
            "/tmp/sh-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&p);
        TempDir(p)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Fast timings: still-working every 20 ms, warnings at 150/250/350 ms
/// (plus 10 ms grace).
pub fn fast() -> Timings {
    Timings {
        still_working_every: Duration::from_millis(20),
        yellow_after: Duration::from_millis(150),
        orange_after: Duration::from_millis(250),
        red_after: Duration::from_millis(350),
        grace: Duration::from_millis(10),
        check_every: Duration::from_millis(5),
        hello_timeout: Duration::from_secs(2),
    }
}

/// Collects a node's events so a test can wait for them.
#[derive(Clone)]
pub struct Events {
    rx: Arc<Mutex<mpsc::Receiver<Event>>>,
    seen: Arc<Mutex<Vec<Event>>>,
}

impl Events {
    /// Returns the event log and a config that sends events into it.
    pub fn attach(cfg: Config) -> (Config, Events) {
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let cfg = cfg.sink(move |e| {
            let _ = tx.lock().unwrap().send(e);
        });
        let events = Events {
            rx: Arc::new(Mutex::new(rx)),
            seen: Arc::new(Mutex::new(Vec::new())),
        };
        (cfg, events)
    }

    fn drain(&self) {
        let rx = self.rx.lock().unwrap();
        let mut seen = self.seen.lock().unwrap();
        while let Ok(e) = rx.try_recv() {
            seen.push(e);
        }
    }

    /// Every event so far.
    pub fn all(&self) -> Vec<Event> {
        self.drain();
        self.seen.lock().unwrap().clone()
    }

    /// Waits for the first event (seen or new) matching `f`; panics after
    /// `timeout`.
    pub fn wait_for(&self, timeout: Duration, f: impl Fn(&Event) -> bool) -> Event {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(e) = self.all().into_iter().find(|e| f(e)) {
                return e;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(
                !left.is_zero(),
                "timed out waiting; events: {:?}",
                self.all()
            );
            let rx = self.rx.lock().unwrap();
            if let Ok(e) = rx.recv_timeout(left) {
                self.seen.lock().unwrap().push(e);
            }
        }
    }

    pub fn warnings(&self) -> Vec<Event> {
        self.all()
            .into_iter()
            .filter(|e| matches!(e, Event::Warning { .. }))
            .collect()
    }
}

/// Polls `cond` every 2 ms until it is true; panics after `timeout`.
pub fn wait_until(timeout: Duration, what: &str, mut cond: impl FnMut() -> bool) {
    let deadline = Instant::now() + timeout;
    while !cond() {
        assert!(Instant::now() < deadline, "timed out waiting for: {what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}
