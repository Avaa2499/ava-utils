//! What a running job shares with the connection it came in on: emitted results waiting
//! for "done", the "still working" flag and the stop flag.

use std::collections::{BTreeMap, HashMap};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde_json::{Value, json};

use crate::frame::{DEFAULT_SIZE_LIMIT, Frame, FrameError, Kind};
use crate::{Level, append_log};

/// The most emitted results kept while waiting for the receiver's "done".
pub(crate) const PENDING_LIMIT: usize = 1000;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One connection, seen from the crate side.
pub(crate) struct Conn {
    writer: Mutex<UnixStream>,
    next_number: AtomicU64,
    pending: Mutex<BTreeMap<u64, Vec<u8>>>,
    jobs: Mutex<HashMap<u64, Arc<JobLink>>>,
}

impl Conn {
    pub(crate) fn new(writer: UnixStream) -> Arc<Self> {
        Arc::new(Self {
            writer: Mutex::new(writer),
            next_number: AtomicU64::new(0),
            pending: Mutex::new(BTreeMap::new()),
            jobs: Mutex::new(HashMap::new()),
        })
    }

    pub(crate) fn send(&self, frame: &Frame) -> Result<(), FrameError> {
        frame.write_to(&mut *lock(&self.writer), DEFAULT_SIZE_LIMIT)
    }

    /// The receiver is done with emitted message `number`: free it.
    pub(crate) fn acknowledge(&self, number: u64) {
        lock(&self.pending).remove(&number);
    }

    pub(crate) fn add_job(&self, link: Arc<JobLink>) {
        lock(&self.jobs).insert(link.number, link);
    }

    pub(crate) fn remove_job(&self, number: u64) {
        lock(&self.jobs).remove(&number);
    }

    /// Nobody is listening any more: every job still running on this connection stops.
    pub(crate) fn stop_all(&self) {
        for link in lock(&self.jobs).values() {
            link.stop.store(true, Ordering::SeqCst);
        }
    }
}

/// One running job.
pub(crate) struct JobLink {
    conn: Arc<Conn>,
    /// The number of the job's own data message.
    pub(crate) number: u64,
    job_id: String,
    name: String,
    crate_dir: PathBuf,
    stop: AtomicBool,
    progressed: AtomicBool,
    finished: AtomicBool,
}

impl JobLink {
    pub(crate) fn new(
        conn: Arc<Conn>,
        number: u64,
        job_id: &str,
        name: &str,
        crate_dir: PathBuf,
    ) -> Arc<Self> {
        Arc::new(Self {
            conn,
            number,
            job_id: job_id.to_string(),
            name: name.to_string(),
            crate_dir,
            stop: AtomicBool::new(false),
            progressed: AtomicBool::new(false),
            finished: AtomicBool::new(false),
        })
    }

    pub(crate) fn conn(&self) -> &Arc<Conn> {
        &self.conn
    }

    pub(crate) fn stopping(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    pub(crate) fn finish(&self) {
        self.finished.store(true, Ordering::SeqCst);
    }

    pub(crate) fn finished(&self) -> bool {
        self.finished.load(Ordering::SeqCst)
    }

    /// True once if the crate reported progress since the last call.
    pub(crate) fn take_progress(&self) -> bool {
        self.progressed.swap(false, Ordering::SeqCst)
    }

    pub(crate) fn progress(&self) {
        self.progressed.store(true, Ordering::SeqCst);
    }

    fn log(&self, level: Level, message: &str) {
        let _ = append_log(&self.crate_dir, &self.name, level, message);
    }

    pub(crate) fn warn(&self, message: &str) {
        self.log(Level::Yellow, message);
    }

    /// Send one result now as its own data message, and keep it until "done".
    pub(crate) fn emit(&self, result: Value) {
        self.progress();
        if self.stopping() {
            return;
        }
        let payload = match serde_json::to_vec(&json!({"job_id": self.job_id, "result": result})) {
            Ok(payload) => payload,
            Err(error) => {
                self.log(Level::Yellow, &format!("emit: result dropped: {error}"));
                return;
            }
        };
        let number = self.conn.next_number.fetch_add(1, Ordering::SeqCst) + 1;
        let frame = Frame::data(number, &payload);
        {
            let mut pending = lock(&self.conn.pending);
            pending.insert(number, payload);
            while pending.len() > PENDING_LIMIT {
                pending.pop_first();
                self.log(
                    Level::Red,
                    &format!(
                        "more than {PENDING_LIMIT} emitted results wait for done, oldest dropped"
                    ),
                );
            }
        }
        match self.conn.send(&frame) {
            Ok(()) => {}
            Err(error @ FrameError::TooBig { .. }) => {
                self.conn.acknowledge(number);
                self.log(Level::Yellow, &format!("emit: result dropped: {error}"));
            }
            Err(_) => self.stop.store(true, Ordering::SeqCst),
        }
    }

    /// Log that the job ended because the visitor went away.
    pub(crate) fn log_nobody_waiting(&self) {
        self.log(
            Level::Info,
            &format!("job {}: nobody was waiting, stopped", self.job_id),
        );
    }

    pub(crate) fn still_working(&self) -> Result<(), FrameError> {
        self.conn
            .send(&Frame::new(Kind::StillWorking, self.number, Vec::new()))
    }
}
