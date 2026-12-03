//! Behaviours 2 and 3: hellos and exactly one connection per pair.

mod common;

use std::sync::{Arc, Barrier};
use std::thread;

use common::*;
use socket_helper::{Config, Event, Node, Side};

fn a_cfg(dir: &TempDir) -> Config {
    Config::new("a")
        .base_dir(dir.path())
        .used_by(["b"])
        .timings(fast())
}

fn b_cfg(dir: &TempDir) -> Config {
    Config::new("b")
        .base_dir(dir.path())
        .uses(["a"])
        .timings(fast())
}

#[test]
fn user_started_after_the_used_crate_connects_on_its_own_start() {
    let dir = TempDir::new();
    let a = Node::start(a_cfg(&dir)).unwrap();
    let b = Node::start(b_cfg(&dir)).unwrap();
    assert_eq!(b.connected_sources(), ["a"]);
    wait_until(WAIT, "a sees b", || a.connected_users() == ["b"]);
}

#[test]
fn user_started_first_is_connected_by_the_i_exist_hello() {
    let dir = TempDir::new();
    let (cfg, b_events) = Events::attach(b_cfg(&dir));
    let b = Node::start(cfg).unwrap();
    assert!(b.connected_sources().is_empty(), "a is not running yet");

    let a = Node::start(a_cfg(&dir)).unwrap();
    // a's start returns once b has acted on "I exist".
    assert_eq!(b.connected_sources(), ["a"]);
    b_events.wait_for(WAIT, |e| {
        *e == Event::Connected {
            peer: "a".into(),
            side: Side::Uses,
        }
    });
    wait_until(WAIT, "a sees b", || a.connected_users() == ["b"]);

    // The connection works: the user opened it, data flows down it.
    let (id, n) = a.send(b"hi".to_vec());
    assert_eq!(n, 1);
    let m = b.recv_timeout(WAIT).unwrap();
    assert_eq!(m.id, id);
    m.done();
    wait_until(WAIT, "done", || a.pending_total() == 0);
}

#[test]
fn starting_at_the_same_moment_gives_exactly_one_connection() {
    for round in 0..100 {
        let dir = TempDir::new();
        let barrier = Arc::new(Barrier::new(2));
        let (ba, bb) = (barrier.clone(), barrier.clone());
        let (ca, cb) = (a_cfg(&dir), b_cfg(&dir));
        let ta = thread::spawn(move || {
            ba.wait();
            Node::start(ca).unwrap()
        });
        let tb = thread::spawn(move || {
            bb.wait();
            Node::start(cb).unwrap()
        });
        let (a, b) = (ta.join().unwrap(), tb.join().unwrap());
        // Both starts have returned: b's own connect attempt and its handling
        // of a's "I exist" are both finished.
        assert_eq!(b.connected_sources(), ["a"], "round {round}");
        assert_eq!(b.connections_opened(), 1, "round {round}");
        wait_until(WAIT, "a sees b", || a.connected_users() == ["b"]);
        assert_eq!(a.connections_accepted(), 1, "round {round}");
    }
}

#[test]
fn restarted_used_crate_is_reconnected_by_its_i_exist_hello() {
    let dir = TempDir::new();
    let (cfg, b_events) = Events::attach(b_cfg(&dir));
    let b = Node::start(cfg).unwrap();
    let a = Node::start(a_cfg(&dir)).unwrap();
    assert_eq!(b.connections_opened(), 1);

    drop(a);
    b_events.wait_for(WAIT, |e| {
        *e == Event::Disconnected {
            peer: "a".into(),
            side: Side::Uses,
        }
    });
    let a = Node::start(a_cfg(&dir)).unwrap();
    assert_eq!(b.connected_sources(), ["a"]);
    assert_eq!(b.connections_opened(), 2);
    wait_until(WAIT, "a sees b", || a.connected_users() == ["b"]);
    assert_eq!(a.connections_accepted(), 1);
}

#[test]
fn used_crate_restarted_before_the_user_noticed_still_gets_reconnected() {
    // No wait for the Disconnected event: the "I exist" from the new a may
    // arrive while b still holds the dead connection. The instance id in
    // the hello tells b to replace it.
    for _ in 0..50 {
        let dir = TempDir::new();
        let b = Node::start(b_cfg(&dir)).unwrap();
        let a = Node::start(a_cfg(&dir)).unwrap();
        drop(a);
        let a = Node::start(a_cfg(&dir)).unwrap();
        assert_eq!(b.connected_sources(), ["a"]);
        wait_until(WAIT, "a sees b", || a.connected_users() == ["b"]);
        let (id, n) = a.send(b"x".to_vec());
        assert_eq!(n, 1);
        let m = b.recv_timeout(WAIT).unwrap();
        assert_eq!(m.id, id);
    }
}

#[test]
fn a_crate_says_hello_to_both_groups() {
    // m uses s and is used by u: one start connects it both ways.
    let dir = TempDir::new();
    let s = Node::start(
        Config::new("s")
            .base_dir(dir.path())
            .used_by(["m"])
            .timings(fast()),
    )
    .unwrap();
    let u = Node::start(
        Config::new("u")
            .base_dir(dir.path())
            .uses(["m"])
            .timings(fast()),
    )
    .unwrap();
    let m = Node::start(
        Config::new("m")
            .base_dir(dir.path())
            .uses(["s"])
            .used_by(["u"])
            .timings(fast()),
    )
    .unwrap();
    assert_eq!(m.connected_sources(), ["s"]);
    assert_eq!(u.connected_sources(), ["m"]);
    wait_until(WAIT, "s sees m", || s.connected_users() == ["m"]);
    wait_until(WAIT, "m sees u", || m.connected_users() == ["u"]);
}
