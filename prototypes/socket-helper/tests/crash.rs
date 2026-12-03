//! Behaviour 7: a receiver in its own process is killed with SIGKILL.

mod common;

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use common::*;
use socket_helper::{Config, Event, Node, Side};

/// A peer process and the lines it prints.
struct Peer {
    child: Child,
    lines: mpsc::Receiver<String>,
}

impl Peer {
    fn start(dir: &TempDir, name: &str, uses: &str, used_by: &str, mode: &str) -> Peer {
        let mut child = Command::new(env!("CARGO_BIN_EXE_socket-helper-peer"))
            .args([dir.path().to_str().unwrap(), name, uses, used_by, mode])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let out = child.stdout.take().unwrap();
        let (tx, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(out).lines() {
                let Ok(line) = line else { return };
                if tx.send(line).is_err() {
                    return;
                }
            }
        });
        let peer = Peer { child, lines };
        assert_eq!(peer.line(), "ready");
        peer
    }

    fn send(&mut self, text: &str) {
        let stdin = self.child.stdin.as_mut().unwrap();
        writeln!(stdin, "send {text}").unwrap();
        stdin.flush().unwrap();
    }

    fn line(&self) -> String {
        self.lines.recv_timeout(WAIT).expect("peer printed a line")
    }

    /// `Child::kill` sends SIGKILL on Unix: no clean-up runs in the peer.
    fn kill(mut self) {
        self.child.kill().unwrap();
        self.child.wait().unwrap();
    }
}

impl Drop for Peer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn killed_receiver_is_noticed_and_gets_unfinished_work_again_but_not_what_it_missed() {
    let dir = TempDir::new();
    let (cfg, events) = Events::attach(
        Config::new("a")
            .base_dir(dir.path())
            .used_by(["b"])
            .timings(fast()),
    );
    let a = Node::start(cfg).unwrap();

    // b holds every message: it is "still working" on it.
    let b = Peer::start(&dir, "b", "a", "", "hold");
    wait_until(WAIT, "a sees b", || a.connected_users() == ["b"]);
    let (id1, n) = a.send(b"one".to_vec());
    assert_eq!(n, 1);
    assert_eq!(b.line(), format!("got a {id1} one"));
    events.wait_for(WAIT, |e| matches!(e, Event::Received { .. }));

    let killed = Instant::now();
    b.kill();
    events.wait_for(WAIT, |e| {
        *e == Event::Disconnected {
            peer: "b".into(),
            side: Side::UsedBy,
        }
    });
    let noticed = killed.elapsed();
    assert!(
        noticed < Duration::from_millis(500),
        "noticed after {noticed:?}"
    );
    assert_eq!(a.pending("b"), [id1], "unfinished message is kept");

    // Output made while b is down is not held for it.
    let (id2, n) = a.send(b"two".to_vec());
    assert_eq!(n, 0);
    assert_eq!(a.pending("b"), [id1]);

    // b comes back (over its stale socket file) and finishes at once.
    let b = Peer::start(&dir, "b", "a", "", "done");
    assert_eq!(b.line(), format!("got a {id1} one"), "resent");
    wait_until(WAIT, "id1 done", || a.pending_total() == 0);

    // The next line is the next new message: "two" never comes.
    let (id3, n) = a.send(b"three".to_vec());
    assert_eq!(n, 1);
    assert!(id3 > id2);
    assert_eq!(b.line(), format!("got a {id3} three"));
    wait_until(WAIT, "id3 done", || a.pending_total() == 0);
    assert!(events.warnings().is_empty(), "{:?}", events.all());
}

#[test]
fn killed_sender_is_noticed_by_the_receiver_and_reconnects_when_back() {
    // The other direction: a is the separate process, b is in this one.
    let dir = TempDir::new();
    let (cfg, events) = Events::attach(
        Config::new("b")
            .base_dir(dir.path())
            .uses(["a"])
            .timings(fast()),
    );
    let b = Node::start(cfg).unwrap();
    let mut a = Peer::start(&dir, "a", "", "b", "hold");
    // a's start returned only after b connected ("I exist").
    assert_eq!(b.connected_sources(), ["a"]);
    a.send("one");
    let sent = a.line();
    let m = b.recv_timeout(WAIT).unwrap();
    assert_eq!(sent, format!("sent {} 1", m.id));
    assert_eq!(m.payload, b"one");

    let killed = Instant::now();
    a.kill();
    events.wait_for(WAIT, |e| {
        *e == Event::Disconnected {
            peer: "a".into(),
            side: Side::Uses,
        }
    });
    assert!(killed.elapsed() < Duration::from_millis(500));
    assert!(b.connected_sources().is_empty());
    // Finishing work for a dead sender is harmless.
    m.done();

    let mut a = Peer::start(&dir, "a", "", "b", "hold");
    assert_eq!(b.connected_sources(), ["a"]);
    a.send("again");
    assert_eq!(a.line(), "sent 1 1", "new instance, fresh ids");
    let m = b.recv_timeout(WAIT).unwrap();
    assert_eq!(m.payload, b"again");
    m.done();
}
