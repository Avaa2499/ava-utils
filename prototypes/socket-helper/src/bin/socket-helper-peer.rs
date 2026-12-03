//! PROTOTYPE test peer: one node in its own process, so tests can kill it.
//!
//! Usage: socket-helper-peer <base_dir> <name> <uses> <used_by> <hold|done>
//! (`uses` and `used_by` are comma-separated, may be empty).
//!
//! Prints `ready` once started, then `got <from> <id> <payload>` for each
//! message. `hold` keeps every message unfinished (still working forever);
//! `done` finishes each one at once. Each stdin line `send <text>` sends
//! `<text>` as output and prints `sent <id> <receivers>`. Exits when stdin
//! closes. Uses fast timings.

use std::io::{BufRead, Write};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use socket_helper::{Config, Node, Timings};

fn list(s: &str) -> Vec<&str> {
    s.split(',').filter(|s| !s.is_empty()).collect()
}

fn say(out: &Mutex<std::io::Stdout>, line: String) {
    let mut out = out.lock().unwrap();
    writeln!(out, "{line}").unwrap();
    out.flush().unwrap();
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let [_, base_dir, name, uses, used_by, mode] = &args[..] else {
        eprintln!("usage: socket-helper-peer <base_dir> <name> <uses> <used_by> <hold|done>");
        std::process::exit(2);
    };
    let timings = Timings {
        still_working_every: Duration::from_millis(20),
        ..Timings::default()
    };
    let node = Arc::new(
        Node::start(
            Config::new(name.as_str())
                .base_dir(base_dir)
                .uses(list(uses))
                .used_by(list(used_by))
                .timings(timings),
        )
        .expect("start"),
    );
    let out = Arc::new(Mutex::new(std::io::stdout()));
    say(&out, "ready".into());

    let (n, o) = (node.clone(), out.clone());
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            if let Some(text) = line.strip_prefix("send ") {
                let (id, receivers) = n.send(text.as_bytes().to_vec());
                say(&o, format!("sent {id} {receivers}"));
            }
        }
        std::process::exit(0);
    });

    let mut held = Vec::new();
    loop {
        let Some(m) = node.recv_timeout(Duration::from_secs(3600)) else {
            continue;
        };
        say(
            &out,
            format!(
                "got {} {} {}",
                m.from,
                m.id,
                String::from_utf8_lossy(&m.payload)
            ),
        );
        if mode == "done" {
            m.done();
        } else {
            held.push(m);
        }
    }
}
