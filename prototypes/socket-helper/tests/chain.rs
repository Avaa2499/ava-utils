//! A chain of three crates: a -> b -> c (b uses a, c uses b).

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use common::*;
use socket_helper::{Config, Event, Node, Side};

/// b: takes text, gives it upper-cased. Finishes each message once its
/// output is sent.
struct Middle {
    node: Arc<Node>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl Middle {
    fn start(dir: &TempDir) -> Middle {
        let node = Arc::new(
            Node::start(
                Config::new("b")
                    .base_dir(dir.path())
                    .uses(["a"])
                    .used_by(["c"])
                    .timings(fast()),
            )
            .unwrap(),
        );
        let stop = Arc::new(AtomicBool::new(false));
        let (n, s) = (node.clone(), stop.clone());
        let worker = thread::spawn(move || {
            while !s.load(Ordering::SeqCst) {
                if let Some(m) = n.recv_timeout(Duration::from_millis(10)) {
                    n.send(m.payload.to_ascii_uppercase());
                    m.done();
                }
            }
        });
        Middle {
            node,
            stop,
            worker: Some(worker),
        }
    }
}

impl Drop for Middle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.worker.take().unwrap().join().unwrap();
    }
}

fn end_nodes(dir: &TempDir) -> (Node, Events, Node) {
    let (cfg, a_events) = Events::attach(
        Config::new("a")
            .base_dir(dir.path())
            .used_by(["b"])
            .timings(fast()),
    );
    let a = Node::start(cfg).unwrap();
    let c = Node::start(
        Config::new("c")
            .base_dir(dir.path())
            .uses(["b"])
            .timings(fast()),
    )
    .unwrap();
    (a, a_events, c)
}

#[test]
fn data_flows_through_a_chain_of_three() {
    let dir = TempDir::new();
    let (a, a_events, c) = end_nodes(&dir);
    let b = Middle::start(&dir);
    // b connected to a on its start; c was connected by b's "I exist".
    assert_eq!(b.node.connected_sources(), ["a"]);
    assert_eq!(c.connected_sources(), ["b"]);
    wait_until(WAIT, "a sees b", || a.connected_users() == ["b"]);
    wait_until(WAIT, "b sees c", || b.node.connected_users() == ["c"]);

    for word in ["one", "two", "three"] {
        a.send(word.as_bytes().to_vec());
    }
    for word in ["ONE", "TWO", "THREE"] {
        let m = c.recv_timeout(WAIT).expect("c got it");
        assert_eq!((m.from.as_str(), &m.payload[..]), ("b", word.as_bytes()));
        m.done();
    }
    wait_until(WAIT, "a's copies done", || a.pending_total() == 0);
    wait_until(WAIT, "b's copies done", || b.node.pending_total() == 0);
    assert!(a_events.warnings().is_empty());
}

#[test]
fn chain_recovers_when_the_middle_crate_restarts() {
    let dir = TempDir::new();
    let (a, a_events, c) = end_nodes(&dir);
    let b = Middle::start(&dir);
    wait_until(WAIT, "a sees b", || a.connected_users() == ["b"]);
    wait_until(WAIT, "b sees c", || b.node.connected_users() == ["c"]);

    drop(b);
    a_events.wait_for(WAIT, |e| {
        *e == Event::Disconnected {
            peer: "b".into(),
            side: Side::UsedBy,
        }
    });
    wait_until(WAIT, "c notices b gone", || {
        c.connected_sources().is_empty()
    });
    // Made while b is down: not held for it.
    assert_eq!(a.send(b"lost".to_vec()).1, 0);

    let b = Middle::start(&dir);
    assert_eq!(c.connected_sources(), ["b"], "c reconnected by I exist");
    wait_until(WAIT, "a sees b", || a.connected_users() == ["b"]);
    wait_until(WAIT, "b sees c", || b.node.connected_users() == ["c"]);
    a.send(b"back".to_vec());
    let m = c.recv_timeout(WAIT).unwrap();
    assert_eq!(m.payload, b"BACK");
    m.done();
    assert!(c.try_recv().is_none(), "nothing else arrived");
}
