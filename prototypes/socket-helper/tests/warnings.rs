//! Behaviours 5, 6, 8: "still working", yellow / orange / red, fast timings.
//!
//! The sleeps here are the length of a crate's job (the thing under test),
//! not waits for the helper; every wait for the helper uses a timeout.

mod common;

use std::thread::sleep;
use std::time::{Duration, Instant};

use common::*;
use socket_helper::{Config, Event, Level, Node, Side, Timings};

fn pair(dir: &TempDir, b_timings: Timings) -> (Node, Events, Node) {
    pair_with(dir, fast(), b_timings)
}

fn pair_with(dir: &TempDir, a_timings: Timings, b_timings: Timings) -> (Node, Events, Node) {
    let (cfg, events) = Events::attach(
        Config::new("a")
            .base_dir(dir.path())
            .used_by(["b"])
            .timings(a_timings),
    );
    let a = Node::start(cfg).unwrap();
    let b = Node::start(
        Config::new("b")
            .base_dir(dir.path())
            .uses(["a"])
            .timings(b_timings),
    )
    .unwrap();
    wait_until(WAIT, "a sees b", || a.connected_users() == ["b"]);
    (a, events, b)
}

fn levels(events: &Events, id: u64) -> Vec<Level> {
    events
        .warnings()
        .into_iter()
        .filter_map(|e| match e {
            Event::Warning { id: i, level, .. } if i == id => Some(level),
            _ => None,
        })
        .collect()
}

#[test]
fn still_working_keeps_a_long_job_alive_with_no_warnings() {
    let dir = TempDir::new();
    let (a, events, b) = pair(&dir, fast());
    let (id, _) = a.send(b"long job".to_vec());
    let m = b.recv_timeout(WAIT).unwrap();
    // The job takes twice as long as the red threshold.
    sleep(fast().red_after * 2);
    assert_eq!(a.pending("b"), [id], "still kept while working");
    m.done();
    events.wait_for(WAIT, |e| matches!(e, Event::Done { id: i, .. } if *i == id));
    assert!(events.warnings().is_empty(), "{:?}", events.all());
}

#[test]
fn yellow_orange_then_red_when_still_working_stops() {
    let dir = TempDir::new();
    // b never says "still working" within the test.
    let quiet = Timings {
        still_working_every: Duration::from_secs(3600),
        ..fast()
    };
    let (a, events, b) = pair(&dir, quiet);
    let sent = Instant::now();
    let (id, _) = a.send(b"stuck".to_vec());
    let _m = b.recv_timeout(WAIT).unwrap();
    events.wait_for(WAIT, |e| matches!(e, Event::Received { .. }));

    let red = events.wait_for(WAIT, |e| {
        matches!(
            e,
            Event::Warning {
                level: Level::Red,
                ..
            }
        )
    });
    let t = fast();
    assert!(sent.elapsed() >= t.red_after, "red came too early");
    assert_eq!(
        red,
        Event::Warning {
            peer: "b".into(),
            id,
            level: Level::Red
        }
    );
    assert_eq!(
        levels(&events, id),
        [Level::Yellow, Level::Orange, Level::Red]
    );
    // Still kept: a warning never drops the message.
    assert_eq!(a.pending("b"), [id]);
}

#[test]
fn yellow_comes_at_its_threshold_not_before() {
    let dir = TempDir::new();
    let quiet = Timings {
        still_working_every: Duration::from_secs(3600),
        ..fast()
    };
    let (a, events, b) = pair(&dir, quiet);
    let (id, _) = a.send(b"x".to_vec());
    let _m = b.recv_timeout(WAIT).unwrap();
    let received = Instant::now();
    events.wait_for(WAIT, |e| matches!(e, Event::Warning { .. }));
    // Counted from the last sign of life ("received"), sent just before the
    // message reached us; 20 ms slack covers that gap.
    assert!(received.elapsed() + Duration::from_millis(20) >= fast().yellow_after);
    assert_eq!(levels(&events, id)[0], Level::Yellow);
}

#[test]
fn dropping_a_message_without_done_stops_still_working_and_warns() {
    let dir = TempDir::new();
    let (a, events, b) = pair(&dir, fast());
    let (id, _) = a.send(b"x".to_vec());
    drop(b.recv_timeout(WAIT).unwrap());
    events.wait_for(WAIT, |e| {
        matches!(
            e,
            Event::Warning {
                level: Level::Red,
                ..
            }
        )
    });
    assert_eq!(
        levels(&events, id),
        [Level::Yellow, Level::Orange, Level::Red]
    );
    assert_eq!(a.pending("b"), [id]);
}

#[test]
fn late_still_working_resets_the_warning() {
    let dir = TempDir::new();
    // "Still working" every 200 ms: always past yellow (110), never orange
    // (510). Each one resets the level, so yellow repeats and orange never
    // comes.
    let a_timings = Timings {
        yellow_after: Duration::from_millis(100),
        orange_after: Duration::from_millis(500),
        red_after: Duration::from_millis(700),
        ..fast()
    };
    let slow = Timings {
        still_working_every: Duration::from_millis(200),
        ..fast()
    };
    let (a, events, b) = pair_with(&dir, a_timings, slow);
    let (id, _) = a.send(b"x".to_vec());
    let m = b.recv_timeout(WAIT).unwrap();
    sleep(Duration::from_millis(900));
    m.done();
    events.wait_for(WAIT, |e| matches!(e, Event::Done { .. }));
    let got = levels(&events, id);
    assert!(got.len() >= 2, "yellow should repeat: {got:?}");
    assert!(got.iter().all(|l| *l == Level::Yellow), "{got:?}");
    assert_eq!(a.pending_total(), 0);
}

#[test]
fn no_warnings_while_the_receiver_is_not_connected() {
    let dir = TempDir::new();
    let (a, events, b) = pair(&dir, fast());
    let (id, _) = a.send(b"x".to_vec());
    let m = b.recv_timeout(WAIT).unwrap();
    drop(b);
    events.wait_for(WAIT, |e| {
        *e == Event::Disconnected {
            peer: "b".into(),
            side: Side::UsedBy,
        }
    });
    drop(m);
    sleep(fast().red_after * 2);
    assert!(events.warnings().is_empty(), "{:?}", events.all());
    assert_eq!(a.pending("b"), [id], "kept for the resend");
}
