//! One crate's talking part: its socket file, its connections, keep until
//! done, and the missed-"still working" warnings.
//!
//! Nothing here assumes the crate is its own process: a node is a value with
//! threads behind it, so several nodes can live in one process (the tests do
//! exactly that).

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::config::{Config, Event, Level, Side, Timings};
use crate::wire::{Frame, Kind};

/// The socket file of crate `name` inside `base_dir`.
pub fn socket_path(base_dir: &Path, name: &str) -> PathBuf {
    base_dir.join(format!("{name}.sock"))
}

/// A running node. Dropping it (or calling [`Node::shutdown`]) closes its
/// socket file and every connection.
pub struct Node {
    inner: Arc<Inner>,
    inbox: Mutex<mpsc::Receiver<Incoming>>,
    stop_monitor: Option<mpsc::Sender<()>>,
    threads: Vec<JoinHandle<()>>,
}

/// One message from a crate this node uses. Call [`Incoming::done`] when the
/// work on it is finished. Until then the helper says "still working" for
/// it. Dropping it without `done` stops "still working" but never says
/// "done", so the sender keeps the message and raises warnings.
pub struct Incoming {
    pub from: String,
    pub id: u64,
    pub payload: Vec<u8>,
    job: Job,
}

impl Incoming {
    pub fn done(mut self) {
        self.job.stop_still_working();
        let _ = self
            .job
            .conn
            .write(&Frame::new(Kind::Done, self.id, Vec::new()));
    }
}

struct Job {
    conn: Arc<Conn>,
    stop: Option<mpsc::Sender<()>>,
    ticker: Option<JoinHandle<()>>,
}

impl Job {
    fn start(conn: Arc<Conn>, id: u64, every: Duration) -> Job {
        let (stop, stopped) = mpsc::channel::<()>();
        let c = conn.clone();
        let ticker = thread::spawn(move || {
            while let Err(RecvTimeoutError::Timeout) = stopped.recv_timeout(every) {
                if c.write(&Frame::new(Kind::StillWorking, id, Vec::new()))
                    .is_err()
                {
                    return;
                }
            }
        });
        Job {
            conn,
            stop: Some(stop),
            ticker: Some(ticker),
        }
    }

    /// Stops the ticker and waits for it, so no "still working" can follow.
    fn stop_still_working(&mut self) {
        self.stop.take();
        if let Some(t) = self.ticker.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.stop_still_working();
    }
}

/// One open connection. Writes from several threads go through `writer`;
/// `ctl` is a second handle used only to shut the socket down.
struct Conn {
    writer: Mutex<UnixStream>,
    ctl: UnixStream,
    generation: u64,
}

impl Conn {
    fn new(stream: &UnixStream, generation: u64) -> io::Result<Arc<Conn>> {
        Ok(Arc::new(Conn {
            writer: Mutex::new(stream.try_clone()?),
            ctl: stream.try_clone()?,
            generation,
        }))
    }

    fn write(&self, frame: &Frame) -> io::Result<()> {
        frame.write_to(&mut *lock(&self.writer))
    }

    fn close(&self) {
        let _ = self.ctl.shutdown(std::net::Shutdown::Both);
    }
}

/// A kept message: sent to one receiver, not done yet.
struct Pending {
    payload: Arc<Vec<u8>>,
    last_sign: Instant,
    level: Option<Level>,
}

/// A crate that uses this node: where output goes.
#[derive(Default)]
struct Receiver {
    conn: Option<Arc<Conn>>,
    pending: BTreeMap<u64, Pending>,
}

/// A crate this node uses: where input comes from.
struct Source {
    conn: Arc<Conn>,
    instance: u64,
}

struct Inner {
    name: String,
    base_dir: PathBuf,
    uses: Vec<String>,
    used_by: Vec<String>,
    timings: Timings,
    sink: Option<crate::Sink>,
    instance: u64,
    path: PathBuf,
    stopping: AtomicBool,
    next_id: AtomicU64,
    next_generation: AtomicU64,
    receivers: Mutex<HashMap<String, Receiver>>,
    sources: Mutex<HashMap<String, Source>>,
    /// Held while connecting to a source, so two attempts (own start and an
    /// "I exist" hello) can never open two connections to the same crate.
    connecting: Mutex<()>,
    inbox: mpsc::Sender<Incoming>,
    accepted: AtomicUsize,
    opened: AtomicUsize,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn new_instance_id() -> u64 {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let id = nanos
        ^ ((std::process::id() as u64) << 32)
        ^ COUNTER.fetch_add(1, Ordering::Relaxed).rotate_left(17);
    id.max(1)
}

/// Binds the socket file, removing a stale one left by a crash. Fails if a
/// live crate already answers on it.
fn bind(path: &Path) -> io::Result<UnixListener> {
    match UnixListener::bind(path) {
        Err(e) if e.kind() == io::ErrorKind::AddrInUse => {
            if UnixStream::connect(path).is_ok() {
                return Err(io::Error::new(
                    io::ErrorKind::AddrInUse,
                    format!("{} is already running", path.display()),
                ));
            }
            fs::remove_file(path)?;
            UnixListener::bind(path)
        }
        other => other,
    }
}

impl Node {
    /// Makes the socket file, says hello to the crates it uses (connects to
    /// each that is alive) and to the crates that use it ("I exist").
    pub fn start(cfg: Config) -> io::Result<Node> {
        if cfg.base_dir.as_os_str().is_empty() {
            return Err(crate::default_base_dir().unwrap_err());
        }
        if cfg.name.is_empty() || cfg.name.contains('/') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "bad crate name",
            ));
        }
        fs::create_dir_all(&cfg.base_dir)?;
        fs::set_permissions(&cfg.base_dir, fs::Permissions::from_mode(0o700))?;
        let path = socket_path(&cfg.base_dir, &cfg.name);
        let listener = bind(&path)?;

        let (inbox_tx, inbox_rx) = mpsc::channel();
        let inner = Arc::new(Inner {
            name: cfg.name,
            base_dir: cfg.base_dir,
            uses: cfg.uses,
            used_by: cfg.used_by,
            timings: cfg.timings,
            sink: cfg.sink,
            instance: new_instance_id(),
            path,
            stopping: AtomicBool::new(false),
            next_id: AtomicU64::new(1),
            next_generation: AtomicU64::new(1),
            receivers: Mutex::new(HashMap::new()),
            sources: Mutex::new(HashMap::new()),
            connecting: Mutex::new(()),
            inbox: inbox_tx,
            accepted: AtomicUsize::new(0),
            opened: AtomicUsize::new(0),
        });

        let mut threads = Vec::new();
        let i = inner.clone();
        threads.push(thread::spawn(move || i.accept_loop(listener)));
        let (stop_monitor, monitor_stopped) = mpsc::channel();
        let i = inner.clone();
        threads.push(thread::spawn(move || i.monitor_loop(monitor_stopped)));

        // Hello to the crates it uses: connect to each that is alive.
        for source in inner.uses.clone() {
            inner.connect_source(&source, None);
        }
        // Hello to the crates that use it: "I exist", so they connect.
        for user in inner.used_by.clone() {
            inner.say_i_exist(&user);
        }

        Ok(Node {
            inner,
            inbox: Mutex::new(inbox_rx),
            stop_monitor: Some(stop_monitor),
            threads,
        })
    }

    pub fn name(&self) -> &str {
        &self.inner.name
    }

    pub fn socket_path(&self) -> &Path {
        &self.inner.path
    }

    /// Pushes one output message to every crate that uses this one and is
    /// connected right now, and keeps it until each says "done". Crates that
    /// are not connected do not get it, now or later. Returns the message id
    /// and how many receivers it went to.
    pub fn send(&self, payload: impl Into<Vec<u8>>) -> (u64, usize) {
        let inner = &self.inner;
        let payload = Arc::new(payload.into());
        let id = inner.next_id.fetch_add(1, Ordering::Relaxed);
        let mut targets = Vec::new();
        {
            let mut receivers = lock(&inner.receivers);
            for r in receivers.values_mut() {
                if let Some(conn) = &r.conn {
                    r.pending.insert(
                        id,
                        Pending {
                            payload: payload.clone(),
                            last_sign: Instant::now(),
                            level: None,
                        },
                    );
                    targets.push(conn.clone());
                }
            }
        }
        let frame = Frame::new(Kind::Data, id, payload.to_vec());
        for conn in &targets {
            // A failed write means the receiver is gone; its reader thread
            // notices the close and the message stays kept for the resend.
            let _ = conn.write(&frame);
        }
        (id, targets.len())
    }

    /// Waits up to `timeout` for the next message from a crate this one uses.
    pub fn recv_timeout(&self, timeout: Duration) -> Option<Incoming> {
        lock(&self.inbox).recv_timeout(timeout).ok()
    }

    pub fn try_recv(&self) -> Option<Incoming> {
        lock(&self.inbox).try_recv().ok()
    }

    /// Ids of messages kept for `receiver` (sent, not done yet).
    pub fn pending(&self, receiver: &str) -> Vec<u64> {
        lock(&self.inner.receivers)
            .get(receiver)
            .map(|r| r.pending.keys().copied().collect())
            .unwrap_or_default()
    }

    /// Number of kept messages over all receivers.
    pub fn pending_total(&self) -> usize {
        lock(&self.inner.receivers)
            .values()
            .map(|r| r.pending.len())
            .sum()
    }

    /// Crates that use this one and have an open connection to it.
    pub fn connected_users(&self) -> Vec<String> {
        let mut v: Vec<String> = lock(&self.inner.receivers)
            .iter()
            .filter(|(_, r)| r.conn.is_some())
            .map(|(n, _)| n.clone())
            .collect();
        v.sort();
        v
    }

    /// Crates this one uses and has an open connection to.
    pub fn connected_sources(&self) -> Vec<String> {
        let mut v: Vec<String> = lock(&self.inner.sources).keys().cloned().collect();
        v.sort();
        v
    }

    /// How many connections from users this node has accepted since start.
    pub fn connections_accepted(&self) -> usize {
        self.inner.accepted.load(Ordering::SeqCst)
    }

    /// How many connections to sources this node has opened since start.
    pub fn connections_opened(&self) -> usize {
        self.inner.opened.load(Ordering::SeqCst)
    }

    /// Closes the socket file and every connection. Kept messages are lost
    /// (messages are never saved to disk).
    pub fn shutdown(self) {}

    fn stop(&mut self) {
        let inner = &self.inner;
        if inner.stopping.swap(true, Ordering::SeqCst) {
            return;
        }
        // Wake the accept loop so it sees `stopping`.
        let _ = UnixStream::connect(&inner.path);
        self.stop_monitor.take();
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
        let _ = fs::remove_file(&inner.path);
        for r in lock(&inner.receivers).values_mut() {
            if let Some(c) = r.conn.take() {
                c.close();
            }
        }
        for (_, s) in lock(&inner.sources).drain() {
            s.conn.close();
        }
    }
}

impl Drop for Node {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Inner {
    fn emit(&self, event: Event) {
        if self.stopping.load(Ordering::SeqCst) {
            return;
        }
        if let Some(sink) = &self.sink {
            sink(event);
        }
    }

    fn generation(&self) -> u64 {
        self.next_generation.fetch_add(1, Ordering::Relaxed)
    }

    fn accept_loop(self: Arc<Self>, listener: UnixListener) {
        for stream in listener.incoming() {
            if self.stopping.load(Ordering::SeqCst) {
                return;
            }
            let Ok(stream) = stream else { continue };
            let me = self.clone();
            thread::spawn(move || me.handle_incoming(stream));
        }
    }

    /// First frame on a connection someone opened to us decides what it is.
    fn handle_incoming(self: Arc<Self>, mut stream: UnixStream) {
        let _ = stream.set_read_timeout(Some(self.timings.hello_timeout));
        let Ok(Some(hello)) = Frame::read_from(&mut stream) else {
            return;
        };
        let Ok(peer) = String::from_utf8(hello.body) else {
            return;
        };
        match hello.kind {
            Kind::HelloUse if self.used_by.contains(&peer) => {
                let _ = stream.set_read_timeout(None);
                self.serve_receiver(peer, stream);
            }
            Kind::HelloExist if self.uses.contains(&peer) => {
                self.connect_source(&peer, Some(hello.id));
                // Tell the sender of the hello we have acted on it, so its
                // start returns only once every live user had its chance
                // to connect.
                let _ = Frame::new(Kind::Welcome, self.instance, self.name.as_bytes())
                    .write_to(&mut stream);
            }
            _ => {} // Unknown crate or unexpected frame: just close.
        }
    }

    /// A crate that uses us connected. Register it, resend what it had not
    /// finished, then read its replies until it goes away.
    fn serve_receiver(self: Arc<Self>, peer: String, mut stream: UnixStream) {
        let generation = self.generation();
        let Ok(conn) = Conn::new(&stream, generation) else {
            return;
        };
        {
            // Hold the writer while registering, so the welcome is on the
            // wire before any data a concurrent `send` pushes, and the user
            // only hears "welcome" once it is registered here (so a send
            // right after its connect reaches it).
            let mut writer = lock(&conn.writer);
            let resend: Vec<Frame> = {
                let mut receivers = lock(&self.receivers);
                let r = receivers.entry(peer.clone()).or_default();
                if let Some(old) = r.conn.replace(conn.clone()) {
                    old.close();
                }
                let now = Instant::now();
                r.pending
                    .iter_mut()
                    .map(|(id, p)| {
                        p.last_sign = now;
                        p.level = None;
                        Frame::new(Kind::Data, *id, p.payload.to_vec())
                    })
                    .collect()
            };
            self.accepted.fetch_add(1, Ordering::SeqCst);
            let welcome = Frame::new(Kind::Welcome, self.instance, self.name.as_bytes());
            // A failed write: the reader below sees the close and cleans up.
            let _ = std::iter::once(&welcome)
                .chain(&resend)
                .try_for_each(|f| f.write_to(&mut *writer));
        }
        self.emit(Event::Connected {
            peer: peer.clone(),
            side: Side::UsedBy,
        });

        // Ends when a read returns 0 bytes (the receiver is gone) or fails.
        while let Ok(Some(frame)) = Frame::read_from(&mut stream) {
            let event = {
                let mut receivers = lock(&self.receivers);
                let Some(r) = receivers.get_mut(&peer) else {
                    break;
                };
                match frame.kind {
                    Kind::Received | Kind::StillWorking => {
                        if let Some(p) = r.pending.get_mut(&frame.id) {
                            p.last_sign = Instant::now();
                            p.level = None;
                        }
                        (frame.kind == Kind::Received).then(|| Event::Received {
                            peer: peer.clone(),
                            id: frame.id,
                        })
                    }
                    Kind::Done => r.pending.remove(&frame.id).map(|_| Event::Done {
                        peer: peer.clone(),
                        id: frame.id,
                    }),
                    _ => None,
                }
            };
            if let Some(e) = event {
                self.emit(e);
            }
        }

        let gone = {
            let mut receivers = lock(&self.receivers);
            match receivers.get_mut(&peer) {
                Some(r) if r.conn.as_ref().is_some_and(|c| c.generation == generation) => {
                    r.conn = None;
                    true
                }
                _ => false,
            }
        };
        conn.close();
        if gone {
            self.emit(Event::Disconnected {
                peer,
                side: Side::UsedBy,
            });
        }
    }

    /// Tells `user` "I exist" on a short connection. Refused = not running.
    /// Waits (up to `hello_timeout`) until the user has acted on it.
    fn say_i_exist(&self, user: &str) {
        let Ok(mut s) = UnixStream::connect(socket_path(&self.base_dir, user)) else {
            return;
        };
        let hello = Frame::new(Kind::HelloExist, self.instance, self.name.as_bytes());
        if hello.write_to(&mut s).is_ok() {
            let _ = s.set_read_timeout(Some(self.timings.hello_timeout));
            let _ = Frame::read_from(&mut s);
        }
    }

    /// Opens the one connection to `source`, unless it is already open.
    /// `announced` is the instance id from an "I exist" hello: if it differs
    /// from the instance we are connected to, that one has died (we just
    /// have not read the close yet) and the connection is replaced.
    fn connect_source(self: &Arc<Self>, source: &str, announced: Option<u64>) {
        let _guard = lock(&self.connecting);
        if self.stopping.load(Ordering::SeqCst) {
            return;
        }
        if let Some(s) = lock(&self.sources).get(source)
            && announced.is_none_or(|a| a == s.instance)
        {
            return;
        }
        let Ok(mut stream) = UnixStream::connect(socket_path(&self.base_dir, source)) else {
            return; // Not running; it will say "I exist" when it starts.
        };
        if Frame::new(Kind::HelloUse, 0, self.name.as_bytes())
            .write_to(&mut stream)
            .is_err()
        {
            return;
        }
        let _ = stream.set_read_timeout(Some(self.timings.hello_timeout));
        let welcome = match Frame::read_from(&mut stream) {
            Ok(Some(f)) if f.kind == Kind::Welcome => f,
            _ => return,
        };
        let _ = stream.set_read_timeout(None);
        let generation = self.generation();
        let Ok(conn) = Conn::new(&stream, generation) else {
            return;
        };
        if let Some(old) = lock(&self.sources).insert(
            source.to_string(),
            Source {
                conn: conn.clone(),
                instance: welcome.id,
            },
        ) {
            old.conn.close();
        }
        self.opened.fetch_add(1, Ordering::SeqCst);
        self.emit(Event::Connected {
            peer: source.to_string(),
            side: Side::Uses,
        });
        let me = self.clone();
        let source = source.to_string();
        thread::spawn(move || me.read_source(source, stream, conn));
    }

    /// Reads data from a source: replies "received" at once and hands the
    /// message to the crate.
    fn read_source(self: Arc<Self>, source: String, mut stream: UnixStream, conn: Arc<Conn>) {
        while let Ok(Some(frame)) = Frame::read_from(&mut stream) {
            if frame.kind != Kind::Data {
                continue;
            }
            if conn
                .write(&Frame::new(Kind::Received, frame.id, Vec::new()))
                .is_err()
            {
                break;
            }
            let job = Job::start(conn.clone(), frame.id, self.timings.still_working_every);
            let msg = Incoming {
                from: source.clone(),
                id: frame.id,
                payload: frame.body,
                job,
            };
            if self.inbox.send(msg).is_err() {
                break;
            }
        }
        let gone = {
            let mut sources = lock(&self.sources);
            match sources.get(&source) {
                Some(s) if s.conn.generation == conn.generation => {
                    sources.remove(&source);
                    true
                }
                _ => false,
            }
        };
        conn.close();
        if gone {
            self.emit(Event::Disconnected {
                peer: source,
                side: Side::Uses,
            });
        }
    }

    /// Raises yellow / orange / red for kept messages whose receiver went
    /// quiet. Paused while the receiver is not connected.
    fn monitor_loop(self: Arc<Self>, stopped: mpsc::Receiver<()>) {
        let t = &self.timings;
        let steps = [
            (Level::Yellow, t.yellow_after),
            (Level::Orange, t.orange_after),
            (Level::Red, t.red_after),
        ];
        while let Err(RecvTimeoutError::Timeout) = stopped.recv_timeout(t.check_every) {
            let mut events = Vec::new();
            {
                let now = Instant::now();
                let mut receivers = lock(&self.receivers);
                for (peer, r) in receivers.iter_mut().filter(|(_, r)| r.conn.is_some()) {
                    for (id, p) in r.pending.iter_mut() {
                        let silence = now.duration_since(p.last_sign);
                        for (level, after) in steps {
                            if silence >= after + t.grace && p.level.is_none_or(|l| l < level) {
                                p.level = Some(level);
                                events.push(Event::Warning {
                                    peer: peer.clone(),
                                    id: *id,
                                    level,
                                });
                            }
                        }
                    }
                }
            }
            for e in events {
                self.emit(e);
            }
        }
    }
}
