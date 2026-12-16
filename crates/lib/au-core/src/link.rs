//! What a running job shares with the connection it came in on: emitted results waiting
//! for "done", the "still working" flag and the stop flag.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};

use crate::frame::{Frame, FrameError, Kind, piece_size, wire_limit};
use crate::limits::Limits;
use crate::{Level, append_log};

/// Set on the number of a data message that carries a job's final reply (the job's own
/// number with this bit on), so the visitor can tell it from an emitted result.
pub(crate) const REPLY_BIT: u64 = 1 << 63;

/// The first byte of a "done" payload whose reply came as data messages (JSON never starts
/// with it).
pub(crate) const DONE_BIG: u8 = 1;

/// Why a data message could not be sent.
pub(crate) enum DataError {
    /// The temp file for a result over the disk size could not be written.
    File(io::Error),
    Frame(FrameError),
}

impl From<FrameError> for DataError {
    fn from(error: FrameError) -> Self {
        Self::Frame(error)
    }
}

/// Make a job ID safe to use in a file name.
fn file_id(id: &str) -> String {
    id.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// Write `bytes` to `<crate_dir>/.<name>.tmp-<id>`.
fn write_temp(crate_dir: &Path, name: &str, id: &str, bytes: &[u8]) -> io::Result<PathBuf> {
    let path = std::path::absolute(crate_dir.join(format!(".{name}.tmp-{}", file_id(id))))?;
    fs::write(&path, bytes).inspect_err(|_| {
        let _ = fs::remove_file(&path);
    })?;
    Ok(path)
}

/// The most emitted results kept while waiting for the receiver's "done".
pub(crate) const PENDING_LIMIT: usize = 1000;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One connection, seen from the crate side.
pub(crate) struct Conn {
    writer: Mutex<UnixStream>,
    pub(crate) limits: Limits,
    next_number: AtomicU64,
    pending: Mutex<BTreeMap<u64, Arc<[u8]>>>,
    room: Condvar,
    /// Temp files made to carry results, by message number, until "done".
    files: Mutex<HashMap<u64, PathBuf>>,
    jobs: Mutex<HashMap<u64, Arc<JobLink>>>,
}

impl Conn {
    pub(crate) fn new(writer: UnixStream, limits: Limits) -> Arc<Self> {
        Arc::new(Self {
            writer: Mutex::new(writer),
            limits,
            next_number: AtomicU64::new(0),
            pending: Mutex::new(BTreeMap::new()),
            room: Condvar::new(),
            files: Mutex::new(HashMap::new()),
            jobs: Mutex::new(HashMap::new()),
        })
    }

    pub(crate) fn send(&self, frame: &Frame) -> Result<(), FrameError> {
        frame.write_to(&mut *lock(&self.writer), wire_limit(self.limits.size_limit))
    }

    /// Send `bytes` as data message `number`: in one message, in pieces, or (over the disk
    /// size) written to a temp file named after `id` and sent as its path. The file stays
    /// until the receiver says "done".
    pub(crate) fn send_data(
        &self,
        number: u64,
        bytes: &[u8],
        crate_dir: &Path,
        name: &str,
        id: &str,
    ) -> Result<(), DataError> {
        if bytes.len() <= self.limits.disk_size {
            let mut writer = lock(&self.writer);
            Frame::write_data(&mut *writer, number, bytes, self.limits.size_limit)?;
            return Ok(());
        }
        let path = write_temp(crate_dir, name, id, bytes).map_err(DataError::File)?;
        lock(&self.files).insert(number, path.clone());
        let sent = self.send(&Frame::data_path(number, &path));
        if sent.is_err() {
            self.acknowledge(number);
        }
        Ok(sent?)
    }

    /// The receiver is done with message `number`: free it, and delete its temp file.
    pub(crate) fn acknowledge(&self, number: u64) {
        if lock(&self.pending).remove(&number).is_some() {
            self.room.notify_all();
        }
        if let Some(path) = lock(&self.files).remove(&number) {
            let _ = fs::remove_file(path);
        }
    }

    /// The connection ended: delete every temp file still waiting for "done".
    pub(crate) fn drop_files(&self) {
        for (_, path) in lock(&self.files).drain() {
            let _ = fs::remove_file(path);
        }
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
        let id = format!("{}-{number}", self.job_id);
        let send = |bytes: &[u8]| {
            self.conn
                .send_data(number, bytes, &self.crate_dir, &self.name, &id)
        };
        let sent = if payload.len() > self.conn.limits.disk_size {
            send(&payload)
        } else {
            let payload: Arc<[u8]> = payload.into();
            {
                let mut pending = lock(&self.conn.pending);
                while pending.len() >= PENDING_LIMIT {
                    pending = self
                        .conn
                        .room
                        .wait_timeout(pending, Duration::from_millis(100))
                        .unwrap_or_else(PoisonError::into_inner)
                        .0;
                    if self.stopping() {
                        return;
                    }
                }
                pending.insert(number, payload.clone());
            }
            send(&payload)
        };
        match sent {
            Ok(()) => {}
            Err(DataError::File(error)) => {
                self.conn.acknowledge(number);
                self.log(Level::Yellow, &format!("emit: result dropped: {error}"));
            }
            Err(DataError::Frame(error @ FrameError::TooBig { .. })) => {
                self.conn.acknowledge(number);
                self.log(Level::Yellow, &format!("emit: result dropped: {error}"));
            }
            Err(DataError::Frame(_)) => self.stop.store(true, Ordering::SeqCst),
        }
    }

    /// Send the job's final reply as "done": in the message if it is up to the size limit,
    /// else as data messages (pieces or a path) followed by a "done" that points at them.
    /// A reply that cannot be written to disk is replaced by `fallback`.
    pub(crate) fn send_done(
        &self,
        payload: Vec<u8>,
        fallback: impl FnOnce(String) -> Vec<u8>,
    ) -> Result<(), FrameError> {
        if payload.len() <= piece_size(self.conn.limits.size_limit) {
            return self
                .conn
                .send(&Frame::new(Kind::Done, self.number, payload));
        }
        let reply_number = self.number | REPLY_BIT;
        match self.conn.send_data(
            reply_number,
            &payload,
            &self.crate_dir,
            &self.name,
            &self.job_id,
        ) {
            Ok(()) => self
                .conn
                .send(&Frame::new(Kind::Done, self.number, vec![DONE_BIG])),
            Err(DataError::File(error)) => {
                let payload = fallback(format!("could not write the result to disk: {error}"));
                self.conn
                    .send(&Frame::new(Kind::Done, self.number, payload))
            }
            Err(DataError::Frame(error)) => Err(error),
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::Reassembler;

    #[test]
    fn a_result_over_the_disk_size_is_a_path_and_is_deleted_after_done() {
        let dir = std::env::temp_dir().join(format!("au-link-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let (ours, mut theirs) = UnixStream::pair().unwrap();
        let limits = Limits {
            size_limit: 64,
            disk_size: 100,
        };
        let conn = Conn::new(ours, limits);
        let bytes = vec![b'z'; 101];
        assert!(conn.send_data(5, &bytes, &dir, "echo", "job/1").is_ok());
        let frame = Frame::read_from(&mut theirs, wire_limit(64)).unwrap();
        let message = Reassembler::new(1000).push(&frame).unwrap().unwrap();
        let crate::frame::Message::Path(path) = message else {
            panic!("expected a path");
        };
        assert_eq!(path, dir.join(".echo.tmp-job_1"));
        assert_eq!(fs::read(&path).unwrap(), bytes);
        conn.acknowledge(5);
        assert!(!path.exists());

        let exactly = vec![b'a'; 100];
        assert!(conn.send_data(6, &exactly, &dir, "echo", "job/2").is_ok());
        let mut reassembler = Reassembler::new(1000);
        let mut got = None;
        while got.is_none() {
            let frame = Frame::read_from(&mut theirs, wire_limit(64)).unwrap();
            got = reassembler.push(&frame).unwrap();
        }
        assert_eq!(got, Some(crate::frame::Message::Bytes(exactly)));
        let _ = fs::remove_dir_all(&dir);
    }

    /// A job on one end of a socket pair that emits `count` results on its own thread.
    fn emitting_job(count: u64) -> (Arc<JobLink>, UnixStream, std::sync::mpsc::Receiver<()>) {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let conn = Conn::new(ours, Limits::default());
        let link = JobLink::new(conn.clone(), 1, "job-1", "echo", std::env::temp_dir());
        conn.add_job(link.clone());
        let (done, finished) = std::sync::mpsc::channel();
        let job = link.clone();
        std::thread::spawn(move || {
            for i in 1..=count {
                job.emit(json!(i));
            }
            let _ = done.send(());
        });
        (link, theirs, finished)
    }

    fn read_result(theirs: &mut UnixStream) -> (u64, Value) {
        let frame = Frame::read_from(theirs, wire_limit(Limits::default().size_limit)).unwrap();
        assert_eq!(frame.kind, Kind::Data);
        let message: Value = serde_json::from_slice(frame.data_bytes().unwrap()).unwrap();
        (frame.number, message["result"].clone())
    }

    #[test]
    fn emit_waits_when_too_many_results_wait_for_done_and_drops_none() {
        let total = PENDING_LIMIT as u64 + 5;
        let (link, mut theirs, finished) = emitting_job(total);
        let mut got = Vec::new();
        for _ in 0..PENDING_LIMIT {
            got.push(read_result(&mut theirs));
        }
        assert!(
            finished.recv_timeout(Duration::from_millis(300)).is_err(),
            "emit went on with {PENDING_LIMIT} results waiting for done"
        );
        assert_eq!(lock(&link.conn().pending).len(), PENDING_LIMIT);
        for number in 1..=total {
            link.conn().acknowledge(number);
            if got.len() < total as usize {
                got.push(read_result(&mut theirs));
            }
        }
        finished.recv_timeout(Duration::from_secs(5)).unwrap();
        let want: Vec<_> = (1..=total).map(|i| (i, json!(i))).collect();
        assert_eq!(got, want);
        assert!(lock(&link.conn().pending).is_empty());
    }

    #[test]
    fn a_job_waiting_in_emit_returns_when_told_to_stop() {
        let (link, mut theirs, finished) = emitting_job(PENDING_LIMIT as u64 + 1);
        for _ in 0..PENDING_LIMIT {
            read_result(&mut theirs);
        }
        assert!(finished.recv_timeout(Duration::from_millis(200)).is_err());
        link.conn().stop_all();
        finished.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(lock(&link.conn().pending).len(), PENDING_LIMIT);
    }
}
