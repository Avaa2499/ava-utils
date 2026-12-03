//! Behaviours 1, 3, 4, 5: socket files, connecting, push, keep until done.

mod common;

use common::*;
use socket_helper::{Config, Event, Node, Side, socket_path};

#[test]
fn start_makes_socket_file_and_shutdown_removes_it() {
    let dir = TempDir::new();
    let a = Node::start(Config::new("a").base_dir(dir.path())).unwrap();
    let path = socket_path(dir.path(), "a");
    assert_eq!(a.socket_path(), path);
    assert!(path.exists());
    a.shutdown();
    assert!(!path.exists());
}

#[test]
fn stale_socket_file_from_a_crash_is_replaced() {
    let dir = TempDir::new();
    std::fs::create_dir_all(dir.path()).unwrap();
    let path = socket_path(dir.path(), "a");
    // A listener dropped without removing its file: what a crash leaves.
    drop(std::os::unix::net::UnixListener::bind(&path).unwrap());
    assert!(path.exists());
    let a = Node::start(Config::new("a").base_dir(dir.path())).unwrap();
    assert!(std::os::unix::net::UnixStream::connect(&path).is_ok());
    drop(a);
}

#[test]
fn second_live_copy_of_a_crate_is_refused() {
    let dir = TempDir::new();
    let _a = Node::start(Config::new("a").base_dir(dir.path())).unwrap();
    let err = Node::start(Config::new("a").base_dir(dir.path()))
        .err()
        .unwrap();
    assert_eq!(err.kind(), std::io::ErrorKind::AddrInUse);
}

#[test]
fn missing_base_dir_is_an_error() {
    let cfg = Config::new("a").base_dir("");
    assert!(Node::start(cfg).is_err());
}

#[test]
fn connect_push_received_done_and_copy_dropped() {
    let dir = TempDir::new();
    let (cfg, a_events) = Events::attach(
        Config::new("a")
            .base_dir(dir.path())
            .used_by(["b"])
            .timings(fast()),
    );
    let a = Node::start(cfg).unwrap();
    let b = Node::start(
        Config::new("b")
            .base_dir(dir.path())
            .uses(["a"])
            .timings(fast()),
    )
    .unwrap();
    // b uses a, so b opens the connection.
    assert_eq!(b.connected_sources(), ["a"]);
    assert_eq!(b.connections_opened(), 1);
    a_events.wait_for(WAIT, |e| {
        *e == Event::Connected {
            peer: "b".into(),
            side: Side::UsedBy,
        }
    });

    let (id, receivers) = a.send(b"hello".to_vec());
    assert_eq!(receivers, 1);

    // Pushed: b gets it without asking.
    let msg = b.recv_timeout(WAIT).expect("b got the message");
    assert_eq!(
        (msg.from.as_str(), msg.id, &msg.payload[..]),
        ("a", id, &b"hello"[..])
    );
    a_events.wait_for(WAIT, |e| {
        *e == Event::Received {
            peer: "b".into(),
            id,
        }
    });
    // Kept until done.
    assert_eq!(a.pending("b"), [id]);

    msg.done();
    a_events.wait_for(WAIT, |e| {
        *e == Event::Done {
            peer: "b".into(),
            id,
        }
    });
    assert!(a.pending("b").is_empty());
    assert_eq!(a.pending_total(), 0);
    assert!(a_events.warnings().is_empty());
}

#[test]
fn several_messages_arrive_in_order_and_each_is_kept_until_its_done() {
    let dir = TempDir::new();
    let a = Node::start(
        Config::new("a")
            .base_dir(dir.path())
            .used_by(["b"])
            .timings(fast()),
    )
    .unwrap();
    let b = Node::start(
        Config::new("b")
            .base_dir(dir.path())
            .uses(["a"])
            .timings(fast()),
    )
    .unwrap();
    wait_until(WAIT, "a sees b", || a.connected_users() == ["b"]);

    let ids: Vec<u64> = (0..20).map(|i| a.send(vec![i]).0).collect();
    let msgs: Vec<_> = (0..20).map(|_| b.recv_timeout(WAIT).unwrap()).collect();
    assert_eq!(msgs.iter().map(|m| m.id).collect::<Vec<_>>(), ids);
    assert_eq!(a.pending("b"), ids);

    // Finish every other one: exactly those copies go.
    let mut left = Vec::new();
    for (i, m) in msgs.into_iter().enumerate() {
        if i % 2 == 0 {
            m.done();
        } else {
            left.push(m);
        }
    }
    let want: Vec<u64> = left.iter().map(|m| m.id).collect();
    wait_until(WAIT, "even ones dropped", || a.pending("b") == want);
    for m in left {
        m.done();
    }
    wait_until(WAIT, "all dropped", || a.pending_total() == 0);
}

#[test]
fn output_goes_to_every_connected_user() {
    let dir = TempDir::new();
    let a = Node::start(
        Config::new("a")
            .base_dir(dir.path())
            .used_by(["b", "c"])
            .timings(fast()),
    )
    .unwrap();
    let b = Node::start(Config::new("b").base_dir(dir.path()).uses(["a"])).unwrap();
    let c = Node::start(Config::new("c").base_dir(dir.path()).uses(["a"])).unwrap();
    wait_until(WAIT, "both connected", || a.connected_users() == ["b", "c"]);
    let (id, n) = a.send(b"x".to_vec());
    assert_eq!(n, 2);
    let mb = b.recv_timeout(WAIT).unwrap();
    let mc = c.recv_timeout(WAIT).unwrap();
    assert_eq!((mb.id, mc.id), (id, id));
    mb.done();
    wait_until(WAIT, "b done", || a.pending("b").is_empty());
    // c's copy is kept independently.
    assert_eq!(a.pending("c"), [id]);
    mc.done();
    wait_until(WAIT, "c done", || a.pending_total() == 0);
}

#[test]
fn crate_not_listed_as_user_is_not_served() {
    let dir = TempDir::new();
    let a = Node::start(Config::new("a").base_dir(dir.path()).used_by(["b"])).unwrap();
    let x = Node::start(Config::new("x").base_dir(dir.path()).uses(["a"])).unwrap();
    assert!(x.connected_sources().is_empty());
    assert!(a.connected_users().is_empty());
    assert_eq!(a.send(b"x".to_vec()).1, 0);
}

#[test]
fn source_not_running_is_fine() {
    let dir = TempDir::new();
    let b = Node::start(Config::new("b").base_dir(dir.path()).uses(["a"])).unwrap();
    assert!(b.connected_sources().is_empty());
    assert!(b.try_recv().is_none());
}
