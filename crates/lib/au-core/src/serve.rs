//! The crate side (`serve`) and the visitor side (`send_job`) of a crate's socket.

use std::fs;
use std::io::{self, BufReader};
use std::os::unix::net::{UnixListener, UnixStream};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::process::Child;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::thread::sleep;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::frame::{BUILD_ID, Frame, FrameError, Kind, Message, Reassembler, wire_limit};
use crate::limits::{Limits, MAX_SETTING};
use crate::link::{Conn, DONE_BIG, JobLink, REPLY_BIT};
use crate::locks::{CRASH_LIMIT, CratePaths, START_TIMEOUT, recover_crashed, take_alive_lock};
use crate::{CrateAdapter, Level, RealCtx, append_log};

/// How often a running job that made progress says "still working".
pub const STILL_WORKING_EVERY: Duration = Duration::from_secs(10);

/// One job as it goes over the socket.
#[derive(Serialize, Deserialize)]
struct Job {
    job_id: String,
    request: Value,
}

/// A job's result as it comes back in "done".
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Reply {
    Ok(Value),
    Error(String),
}

/// Run the crate side: take the alive lock, bind the socket and answer jobs until killed.
pub fn serve(adapter: &'static dyn CrateAdapter, install: &Path) -> Result<(), String> {
    let paths = CratePaths::new(install, adapter.name())?;
    let _alive = take_alive_lock(&paths)?;
    fs::write(&paths.pid_file, std::process::id().to_string())
        .map_err(|e| format!("write pid file: {e}"))?;
    match fs::remove_file(&paths.socket) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("remove old socket: {e}")),
    }
    let listener = UnixListener::bind(&paths.socket)
        .map_err(|e| format!("bind {}: {e}", paths.socket.display()))?;
    if let Ok(note) = fs::read_to_string(&paths.crash_note) {
        log(&paths.crate_dir, adapter.name(), Level::Red, note.trim());
        let _ = fs::remove_file(&paths.crash_note);
    }
    remove_stale_temp(&paths.crate_dir, adapter.name(), STALE_TEMP_AGE);
    install_panic_hook(paths.crate_dir.clone(), adapter.name());
    log(&paths.crate_dir, adapter.name(), Level::Info, "started");
    serve_listener(adapter, install, &listener);
    Ok(())
}

/// A temp file left from a crash is deleted on start once it is this old.
const STALE_TEMP_AGE: Duration = Duration::from_secs(60 * 60);

/// Delete the crate's `.<name>.tmp-*` files in `crate_dir` that are older than `max_age`.
/// None are known at start, so any such file is left from a crash.
pub(crate) fn remove_stale_temp(crate_dir: &Path, name: &str, max_age: Duration) {
    let prefix = format!(".{name}.tmp-");
    let Ok(entries) = fs::read_dir(crate_dir) else {
        return;
    };
    for entry in entries.flatten() {
        if !entry.file_name().to_string_lossy().starts_with(&prefix) {
            continue;
        }
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .is_ok_and(|t| t.elapsed().is_ok_and(|age| age > max_age));
        if old {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// On a panic, write one last red line `panic: <message>` to the crate's log, then let the
/// previous hook run. The panic itself is not caught here.
fn install_panic_hook(crate_dir: std::path::PathBuf, name: &'static str) {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let payload = info.payload();
        let message = payload
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| payload.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "unknown".into());
        let at = info
            .location()
            .map_or(String::new(), |l| format!(" at {l}"));
        log(
            &crate_dir,
            name,
            Level::Red,
            &format!("panic: {message}{at}"),
        );
        previous(info);
    }));
}

/// Accept connections on `listener`, one thread each. Never returns while the listener works.
pub fn serve_listener(adapter: &'static dyn CrateAdapter, install: &Path, listener: &UnixListener) {
    for stream in listener.incoming() {
        match stream {
            Ok(stream) => {
                let install = install.to_path_buf();
                std::thread::spawn(move || connection(adapter, &install, stream));
            }
            Err(error) => {
                log(
                    &install.join(adapter.name()),
                    adapter.name(),
                    Level::Yellow,
                    &format!("accept failed: {error}"),
                );
                sleep(Duration::from_millis(100));
            }
        }
    }
}

fn log(crate_dir: &Path, name: &str, level: Level, message: &str) {
    let _ = append_log(crate_dir, name, level, message);
}

fn connection(adapter: &'static dyn CrateAdapter, install: &Path, stream: UnixStream) {
    let name = adapter.name();
    let crate_dir = install.join(name);
    if let Err(error) = converse(adapter, install, stream)
        && !matches!(&error, FrameError::Io(e) if e.kind() == io::ErrorKind::UnexpectedEof)
    {
        log(
            &crate_dir,
            name,
            Level::Yellow,
            &format!("connection: {error}"),
        );
    }
}

fn converse(
    adapter: &'static dyn CrateAdapter,
    install: &Path,
    stream: UnixStream,
) -> Result<(), FrameError> {
    let conn = Conn::new(stream.try_clone()?, Limits::load(install));
    let mut reader = BufReader::new(stream);
    let result = talk(adapter, install, &conn, &mut reader);
    conn.stop_all();
    conn.drop_files();
    result
}

fn talk(
    adapter: &'static dyn CrateAdapter,
    install: &Path,
    conn: &Arc<Conn>,
    reader: &mut BufReader<UnixStream>,
) -> Result<(), FrameError> {
    let wire = wire_limit(conn.limits.size_limit);
    let hello = Frame::read_from(reader, wire)?;
    let peer = match hello.check_hello() {
        Ok(peer) => peer,
        Err(error) => {
            let reason = error.to_string().into_bytes();
            let _ = conn.send(&Frame::new(Kind::Goodbye, 0, reason));
            return Err(error);
        }
    };
    conn.send(&Frame::hello(adapter.name()))?;

    loop {
        let frame = Frame::read_from(reader, wire)?;
        match frame.kind {
            Kind::Data => {
                conn.send(&Frame::new(Kind::Received, frame.number, Vec::new()))?;
                let job: Job = match frame
                    .data_bytes()
                    .map_err(|e| e.to_string())
                    .and_then(|bytes| serde_json::from_slice(bytes).map_err(|e| e.to_string()))
                {
                    Ok(job) => job,
                    Err(error) => {
                        let reply = Reply::Error(format!("bad job: {error}"));
                        conn.send(&Frame::new(
                            Kind::Done,
                            frame.number,
                            serde_json::to_vec(&reply).expect("reply serializes"),
                        ))?;
                        continue;
                    }
                };
                let link = JobLink::new(
                    conn.clone(),
                    frame.number,
                    &job.job_id,
                    adapter.name(),
                    install.join(adapter.name()),
                );
                conn.add_job(link.clone());
                let install = install.to_path_buf();
                let peer = peer.clone();
                std::thread::spawn(move || {
                    let reply = run_job(adapter, &install, &peer, job, &link);
                    finish_job(&link, reply);
                });
            }
            Kind::Done => conn.acknowledge(frame.number),
            Kind::Goodbye => return Ok(()),
            _ => {}
        }
    }
}

fn finish_job(link: &Arc<JobLink>, reply: Reply) {
    link.conn().remove_job(link.number);
    link.finish();
    if link.stopping() {
        link.log_nobody_waiting();
        return;
    }
    let payload = serde_json::to_vec(&reply).expect("reply serializes");
    let failed = |message: String| serde_json::to_vec(&Reply::Error(message)).expect("serializes");
    if let Err(error) = link.send_done(payload, failed) {
        link.warn(&format!("could not send done: {error}"));
    }
}

/// Every [`STILL_WORKING_EVERY`] while the job runs: "still working", if it made progress.
fn keep_alive(link: &JobLink) {
    let mut last = Instant::now();
    loop {
        sleep(Duration::from_millis(50));
        if link.finished() || link.stopping() {
            return;
        }
        if last.elapsed() >= STILL_WORKING_EVERY {
            last = Instant::now();
            if link.take_progress() && link.still_working().is_err() {
                return;
            }
        }
    }
}

fn run_job(
    adapter: &'static dyn CrateAdapter,
    install: &Path,
    peer: &str,
    job: Job,
    link: &Arc<JobLink>,
) -> Reply {
    let mut ctx = match RealCtx::linked(install, adapter.name(), &job.job_id, link.clone()) {
        Ok(ctx) => ctx,
        Err(error) => return Reply::Error(format!("crate folder: {error}")),
    };
    let crate_dir = install.join(adapter.name());
    log(
        &crate_dir,
        adapter.name(),
        Level::Info,
        &format!("job {} from {peer}", job.job_id),
    );
    let ticker = {
        let link = link.clone();
        std::thread::spawn(move || keep_alive(&link))
    };
    let reply = match catch_unwind(AssertUnwindSafe(|| adapter.run(job.request, &mut ctx))) {
        Ok(Ok(value)) => Reply::Ok(value),
        Ok(Err(message)) => Reply::Error(message),
        Err(_) => {
            log(&crate_dir, adapter.name(), Level::Red, "job panicked");
            Reply::Error("the crate panicked while running the job".into())
        }
    };
    link.finish();
    let _ = ticker.join();
    reply
}

/// Connect to a crate's socket, retrying until it answers or [`START_TIMEOUT`] passes.
fn connect_retry(socket: &Path) -> Result<UnixStream, String> {
    let deadline = Instant::now() + START_TIMEOUT;
    loop {
        match UnixStream::connect(socket) {
            Ok(stream) => return Ok(stream),
            Err(error) if Instant::now() >= deadline => {
                return Err(format!("connect {}: {error}", socket.display()));
            }
            Err(_) => sleep(Duration::from_millis(50)),
        }
    }
}

/// The visitor side: say hello as `visitor`, send one job, wait for "done", return the reply.
/// Results emitted over time are acknowledged and dropped.
pub fn send_job(
    paths: &CratePaths,
    visitor: &str,
    job_id: &str,
    request: Value,
) -> Result<Reply, String> {
    visit_job(
        &paths.socket,
        visitor,
        BUILD_ID,
        job_id,
        request,
        true,
        paths_limits(paths),
        &NEVER,
        &mut |_| {},
        &mut |_| {},
    )
    .map_err(String::from)
}

/// The limits in the `config.toml` of the install folder that holds this crate's folder.
fn paths_limits(paths: &CratePaths) -> Limits {
    paths
        .crate_dir
        .parent()
        .map_or_else(Limits::default, Limits::load)
}

/// A dying crate's listener can still accept a connection in the kernel after an existing
/// connection closes. Only a reply to hello shows that the crate can still serve a visitor.
pub(crate) fn answers_hello(paths: &CratePaths, timeout: Duration) -> bool {
    let Ok(mut stream) = UnixStream::connect(&paths.socket) else {
        return false;
    };
    let wire = wire_limit(paths_limits(paths).size_limit);
    stream.set_read_timeout(Some(timeout)).is_ok()
        && stream.set_write_timeout(Some(timeout)).is_ok()
        && Frame::hello("au").write_to(&mut stream, wire).is_ok()
        && Frame::read_from(&mut stream, wire)
            .is_ok_and(|reply| matches!(reply.kind, Kind::Hello | Kind::Goodbye))
}

/// [`send_job`] with an explicit build id (for tests of the build-id check).
pub fn send_job_as_build(
    socket: &Path,
    visitor: &str,
    build: &str,
    job_id: &str,
    request: Value,
) -> Result<Reply, String> {
    visit_job(
        socket,
        visitor,
        build,
        job_id,
        request,
        true,
        Limits::default(),
        &NEVER,
        &mut |_| {},
        &mut |_| {},
    )
    .map_err(String::from)
}

/// [`send_job`] for jobs that give results over time. `on_result` gets each emitted message
/// (`{"job_id": ..., "result": ...}`) as it arrives. `on_warning` gets `yellow: no progress
/// for 11 s`, then `orange: ... 21 s`, then `red: ... 31 s` (each once) while the crate says
/// nothing; `silent` turns those off for jobs that wait for the outside world by design.
pub fn send_job_streaming(
    paths: &CratePaths,
    visitor: &str,
    job_id: &str,
    request: Value,
    silent: bool,
    on_result: &mut dyn FnMut(&Value),
    on_warning: &mut dyn FnMut(&str),
) -> Result<Reply, String> {
    visit_job(
        &paths.socket,
        visitor,
        BUILD_ID,
        job_id,
        request,
        silent,
        paths_limits(paths),
        &NEVER,
        on_result,
        on_warning,
    )
    .map_err(String::from)
}

/// [`send_job_streaming`] for a visitor that restarts a crashed crate. When the connection
/// drops while waiting for the reply, [`recover_crashed`] brings the crate back (or says why
/// not: the 5th crash in 10 minutes is not restarted), and the same job, with the same job ID,
/// is sent again. Each crash costs at most one resend.
///
/// Setting `stop` closes the connection within a quarter of a second, which tells the crate
/// that nobody is waiting any more; the call then returns the error "stopped".
#[allow(clippy::too_many_arguments)]
pub fn send_job_restarting(
    paths: &CratePaths,
    visitor: &str,
    job_id: &str,
    request: Value,
    silent: bool,
    stop: &AtomicBool,
    spawn: &dyn Fn() -> io::Result<Child>,
    on_result: &mut dyn FnMut(&Value),
    on_warning: &mut dyn FnMut(&str),
) -> Result<Reply, String> {
    let name = paths
        .crate_dir
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    for _ in 0..=CRASH_LIMIT {
        match visit_job(
            &paths.socket,
            visitor,
            BUILD_ID,
            job_id,
            request.clone(),
            silent,
            paths_limits(paths),
            stop,
            on_result,
            on_warning,
        ) {
            Err(VisitError::Dropped) => recover_crashed(paths, &name, spawn)?,
            other => return other.map_err(String::from),
        }
    }
    Err(format!("{name}: connection kept dropping"))
}

/// Why a visit ended without a reply.
enum VisitError {
    /// The connection dropped (end of stream or reset) while waiting for the reply.
    Dropped,
    Failed(String),
}

impl From<String> for VisitError {
    fn from(message: String) -> Self {
        VisitError::Failed(message)
    }
}

impl From<VisitError> for String {
    fn from(error: VisitError) -> Self {
        match error {
            VisitError::Dropped => "connection closed".into(),
            VisitError::Failed(message) => message,
        }
    }
}

fn dropped(error: &FrameError) -> bool {
    matches!(error, FrameError::Io(e) if matches!(
        e.kind(),
        io::ErrorKind::UnexpectedEof
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::BrokenPipe
    ))
}

const WARNINGS: [(u64, &str); 3] = [(11, "yellow"), (21, "orange"), (31, "red")];

/// The stop switch of senders that can't be stopped.
static NEVER: AtomicBool = AtomicBool::new(false);

#[allow(clippy::too_many_arguments)]
fn visit_job(
    socket: &Path,
    visitor: &str,
    build: &str,
    job_id: &str,
    request: Value,
    silent: bool,
    limits: Limits,
    stop: &AtomicBool,
    on_result: &mut dyn FnMut(&Value),
    on_warning: &mut dyn FnMut(&str),
) -> Result<Reply, VisitError> {
    let wire = wire_limit(limits.size_limit);
    let stream = connect_retry(socket)?;
    let mut writer = stream.try_clone().map_err(|e| e.to_string())?;
    let mut reader = BufReader::new(stream);
    let err = |e: FrameError| e.to_string();

    Frame::hello_with_build(visitor, build)
        .write_to(&mut writer, wire)
        .map_err(err)?;
    let answer = Frame::read_from(&mut reader, wire).map_err(err)?;
    if answer.kind == Kind::Goodbye {
        return Err(format!(
            "crate refused the connection: {}",
            String::from_utf8_lossy(&answer.payload)
        )
        .into());
    }
    answer.check_hello().map_err(err)?;

    let job = serde_json::to_vec(&Job {
        job_id: job_id.to_string(),
        request,
    })
    .map_err(|e| e.to_string())?;
    let number = 1;
    Frame::data(number, &job)
        .write_to(&mut writer, wire)
        .map_err(err)?;

    let (frames, arrived) = channel();
    std::thread::spawn(move || {
        loop {
            let frame = Frame::read_from(&mut reader, wire);
            let failed = frame.is_err();
            if frames.send(frame).is_err() || failed {
                return;
            }
        }
    });

    let mut reassembler = Reassembler::new(limits.reassembly_max());
    let mut big_reply: Option<Vec<u8>> = None;
    let mut last_frame = Instant::now();
    let mut warned = 0;
    loop {
        if stop.load(Ordering::Relaxed) {
            let _ = writer.shutdown(std::net::Shutdown::Both);
            return Err(VisitError::Failed("stopped".into()));
        }
        let frame = match arrived.recv_timeout(Duration::from_millis(250)) {
            Ok(Ok(frame)) => frame,
            Ok(Err(error)) if dropped(&error) => return Err(VisitError::Dropped),
            Ok(Err(error)) => return Err(err(error).into()),
            Err(RecvTimeoutError::Timeout) => {
                let silence = last_frame.elapsed().as_secs();
                while !silent && warned < WARNINGS.len() && silence >= WARNINGS[warned].0 {
                    let (seconds, level) = WARNINGS[warned];
                    on_warning(&format!("{level}: no progress for {seconds} s"));
                    warned += 1;
                }
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => return Err(VisitError::Dropped),
        };
        last_frame = Instant::now();
        warned = 0;
        match frame.kind {
            Kind::Done if frame.number == number => {
                let reply = if frame.payload.first() == Some(&DONE_BIG) {
                    let bytes = big_reply
                        .take()
                        .ok_or_else(|| String::from("done came without its reply"))?;
                    serde_json::from_slice(&bytes)
                } else {
                    serde_json::from_slice(&frame.payload)
                }
                .map_err(|e| format!("bad reply: {e}"))?;
                let _ = Frame::new(Kind::Goodbye, 0, Vec::new()).write_to(&mut writer, wire);
                return Ok(reply);
            }
            Kind::Data => {
                let Some(message) = reassembler.push(&frame).map_err(err)? else {
                    continue;
                };
                let bytes = match message {
                    Message::Bytes(bytes) => bytes,
                    Message::Path(path) => read_result_file(&path)?,
                };
                if frame.number & REPLY_BIT != 0 {
                    big_reply = Some(bytes);
                } else {
                    let result: Value =
                        serde_json::from_slice(&bytes).map_err(|e| format!("bad result: {e}"))?;
                    on_result(&result);
                }
                Frame::new(Kind::Received, frame.number, Vec::new())
                    .write_to(&mut writer, wire)
                    .map_err(err)?;
                Frame::new(Kind::Done, frame.number, Vec::new())
                    .write_to(&mut writer, wire)
                    .map_err(err)?;
            }
            Kind::Goodbye => {
                return Err(String::from("crate said goodbye before it was done").into());
            }
            _ => {}
        }
    }
}

/// Read a result the crate left in a file. The crate deletes it once told "done".
fn read_result_file(path: &Path) -> Result<Vec<u8>, String> {
    let size = fs::metadata(path)
        .map_err(|e| format!("result file {}: {e}", path.display()))?
        .len();
    if size > MAX_SETTING as u64 {
        return Err(format!(
            "result file {} is {size} bytes, over 4 GiB",
            path.display()
        ));
    }
    fs::read(path).map_err(|e| format!("result file {}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::DEFAULT_SIZE_LIMIT;
    use serde_json::json;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Echo;

    impl CrateAdapter for Echo {
        fn name(&self) -> &'static str {
            "echo"
        }
        fn manifest(&self) -> &'static str {
            ""
        }
        fn parse_args(&self, _args: &[String]) -> Result<Value, String> {
            Ok(Value::Null)
        }
        fn run(&self, request: Value, ctx: &mut RealCtx) -> Result<Value, String> {
            match request.get("do").and_then(Value::as_str) {
                Some("fail") => Err("asked to fail".into()),
                Some("panic") => panic!("asked to panic"),
                Some("big") => {
                    let n = request["n"].as_u64().unwrap_or(0) as usize;
                    Ok(json!("x".repeat(n)))
                }
                Some("emit_big") => {
                    let n = request["n"].as_u64().unwrap_or(0) as usize;
                    crate::Ctx::<Value>::emit(ctx, json!("y".repeat(n)));
                    Ok(json!("emitted"))
                }
                Some("emit3") => {
                    for n in 1..=3 {
                        crate::Ctx::<Value>::emit(ctx, json!(n));
                    }
                    Ok(json!("emitted"))
                }
                Some("slow") => {
                    let start = Instant::now();
                    while start.elapsed() < Duration::from_millis(11_500) {
                        crate::Ctx::<Value>::progress(ctx);
                        sleep(Duration::from_millis(100));
                    }
                    Ok(json!("slow done"))
                }
                Some("quiet") => {
                    sleep(Duration::from_millis(12_000));
                    Ok(json!("quiet done"))
                }
                Some("wait") => {
                    while !crate::Ctx::<Value>::stopping(ctx) {
                        sleep(Duration::from_millis(20));
                    }
                    WAIT_STOPPED.store(true, Ordering::SeqCst);
                    Ok(json!("stopped"))
                }
                Some("wait_for_stop_switch") => {
                    while !crate::Ctx::<Value>::stopping(ctx) {
                        sleep(Duration::from_millis(20));
                    }
                    SWITCH_STOPPED.store(true, Ordering::SeqCst);
                    Ok(json!("stopped"))
                }
                _ => Ok(json!({"job": crate::Ctx::<()>::job_id(ctx), "request": request})),
            }
        }
    }

    static ECHO: Echo = Echo;
    static WAIT_STOPPED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    static SWITCH_STOPPED: std::sync::atomic::AtomicBool =
        std::sync::atomic::AtomicBool::new(false);

    fn start() -> (PathBuf, PathBuf) {
        start_with("")
    }

    fn start_with(config: &str) -> (PathBuf, PathBuf) {
        static N: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "au-serve-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        let paths = CratePaths::new(&dir, "echo").unwrap();
        fs::create_dir_all(&paths.run_dir).unwrap();
        fs::write(dir.join("config.toml"), config).unwrap();
        let listener = UnixListener::bind(&paths.socket).unwrap();
        let install = dir.clone();
        std::thread::spawn(move || serve_listener(&ECHO, &install, &listener));
        (dir, paths.socket)
    }

    fn send(socket: &Path, build: &str, request: Value) -> Result<Reply, String> {
        send_job_as_build(socket, "test", build, "job-7", request)
    }

    #[test]
    fn job_round_trip_with_job_id() {
        let (_dir, socket) = start();
        let reply = send(&socket, BUILD_ID, json!({"a": 1})).unwrap();
        assert_eq!(
            reply,
            Reply::Ok(json!({"job": "job-7", "request": {"a": 1}}))
        );
    }

    #[test]
    fn crate_error_comes_back_as_message() {
        let (_dir, socket) = start();
        let reply = send(&socket, BUILD_ID, json!({"do": "fail"})).unwrap();
        assert_eq!(reply, Reply::Error("asked to fail".into()));
    }

    #[test]
    fn panic_does_not_kill_the_crate() {
        let (_dir, socket) = start();
        let reply = send(&socket, BUILD_ID, json!({"do": "panic"})).unwrap();
        assert!(matches!(reply, Reply::Error(m) if m.contains("panicked")));
        assert!(matches!(
            send(&socket, BUILD_ID, json!({})).unwrap(),
            Reply::Ok(_)
        ));
    }

    fn temp_files(dir: &Path) -> Vec<PathBuf> {
        let Ok(entries) = fs::read_dir(dir.join("echo")) else {
            return Vec::new();
        };
        entries
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with(".echo.tmp-"))
            .map(|e| e.path())
            .collect()
    }

    fn wait_no_temp_files(dir: &Path) {
        let start = Instant::now();
        while !temp_files(dir).is_empty() {
            assert!(start.elapsed() < Duration::from_secs(5), "temp file stayed");
            sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn a_big_result_comes_back_in_pieces() {
        let (_dir, socket) = start();
        let n = 1024 * 1024;
        let reply = send(&socket, BUILD_ID, json!({"do": "big", "n": n})).unwrap();
        assert_eq!(reply, Reply::Ok(json!("x".repeat(n))));
    }

    #[test]
    fn a_result_over_the_disk_size_goes_as_a_path_and_the_file_is_deleted() {
        let (dir, _socket) = start_with("size_limit = 64\ndisk_size = 100\n");
        let paths = CratePaths::new(&dir, "echo").unwrap();
        let reply = send_job(&paths, "test", "job-9", json!({"do": "big", "n": 5000})).unwrap();
        assert_eq!(reply, Reply::Ok(json!("x".repeat(5000))));
        wait_no_temp_files(&dir);
    }

    #[test]
    fn a_big_emitted_result_uses_the_same_rules() {
        for config in ["", "size_limit = 64\ndisk_size = 100\n"] {
            let (dir, _socket) = start_with(config);
            let paths = CratePaths::new(&dir, "echo").unwrap();
            let mut got = Vec::new();
            let reply = send_job_streaming(
                &paths,
                "test",
                "job-3",
                json!({"do": "emit_big", "n": 200_000}),
                true,
                &mut |r| got.push(r.clone()),
                &mut |_| {},
            )
            .unwrap();
            assert_eq!(reply, Reply::Ok(json!("emitted")));
            assert_eq!(
                got,
                vec![json!({"job_id": "job-3", "result": "y".repeat(200_000)})]
            );
            wait_no_temp_files(&dir);
        }
    }

    #[test]
    fn leftover_temp_files_older_than_an_hour_are_removed_on_start() {
        let dir = std::env::temp_dir().join(format!("au-stale-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let old = dir.join(".echo.tmp-old");
        let new = dir.join(".echo.tmp-new");
        let other = dir.join(".other.tmp-old");
        for file in [&old, &new, &other] {
            fs::write(file, "x").unwrap();
        }
        for file in [&old, &other] {
            let two_hours_ago = std::time::SystemTime::now() - Duration::from_secs(2 * 3600);
            fs::File::options()
                .write(true)
                .open(file)
                .unwrap()
                .set_modified(two_hours_ago)
                .unwrap();
        }
        remove_stale_temp(&dir, "echo", STALE_TEMP_AGE);
        assert!(!old.exists());
        assert!(new.exists());
        assert!(other.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn oversized_job_is_refused_by_the_sender() {
        let (_dir, socket) = start();
        let error = send(&socket, BUILD_ID, json!("x".repeat(100_000))).unwrap_err();
        assert!(error.contains("size limit"));
    }

    #[test]
    fn different_build_is_refused_and_closed() {
        let (_dir, socket) = start();
        let error = send(&socket, "some-other-build", json!({})).unwrap_err();
        assert!(error.contains("build id mismatch"), "{error}");
    }

    #[test]
    fn two_jobs_at_once() {
        let (_dir, socket) = start();
        let handles: Vec<_> = (0..4)
            .map(|i| {
                let socket = socket.clone();
                std::thread::spawn(move || send(&socket, BUILD_ID, json!({"i": i})).unwrap())
            })
            .collect();
        for handle in handles {
            assert!(matches!(handle.join().unwrap(), Reply::Ok(_)));
        }
    }
    /// Connect by hand, say hello and send one job; returns the open connection.
    fn raw_job(socket: &Path, request: Value) -> (UnixStream, BufReader<UnixStream>) {
        let stream = UnixStream::connect(socket).unwrap();
        let mut writer = stream.try_clone().unwrap();
        let mut reader = BufReader::new(stream);
        Frame::hello("test")
            .write_to(&mut writer, DEFAULT_SIZE_LIMIT)
            .unwrap();
        Frame::read_from(&mut reader, DEFAULT_SIZE_LIMIT)
            .unwrap()
            .check_hello()
            .unwrap();
        let job = serde_json::to_vec(&Job {
            job_id: "job-9".into(),
            request,
        })
        .unwrap();
        Frame::data(1, &job)
            .write_to(&mut writer, DEFAULT_SIZE_LIMIT)
            .unwrap();
        (writer, reader)
    }

    #[test]
    fn three_results_arrive_in_order_and_are_acknowledged() {
        let (_dir, socket) = start();
        let (mut writer, mut reader) = raw_job(&socket, json!({"do": "emit3"}));
        let mut results = Vec::new();
        let reply = loop {
            let frame = Frame::read_from(&mut reader, DEFAULT_SIZE_LIMIT).unwrap();
            match frame.kind {
                Kind::Received => assert_eq!(frame.number, 1),
                Kind::Data => {
                    let message: Value =
                        serde_json::from_slice(frame.data_bytes().unwrap()).unwrap();
                    assert_eq!(message["job_id"], "job-9");
                    results.push((frame.number, message["result"].clone()));
                    for kind in [Kind::Received, Kind::Done] {
                        Frame::new(kind, frame.number, Vec::new())
                            .write_to(&mut writer, DEFAULT_SIZE_LIMIT)
                            .unwrap();
                    }
                }
                Kind::Done => break serde_json::from_slice::<Reply>(&frame.payload).unwrap(),
                _ => {}
            }
        };
        assert_eq!(results, vec![(1, json!(1)), (2, json!(2)), (3, json!(3))]);
        assert_eq!(reply, Reply::Ok(json!("emitted")));
    }

    #[test]
    fn streaming_visitor_sees_each_result_then_the_reply() {
        let (dir, _socket) = start();
        let paths = CratePaths::new(&dir, "echo").unwrap();
        let mut seen = Vec::new();
        let reply = send_job_streaming(
            &paths,
            "test",
            "job-1",
            json!({"do": "emit3"}),
            false,
            &mut |value| seen.push(value["result"].clone()),
            &mut |warning| panic!("unexpected warning {warning}"),
        )
        .unwrap();
        assert_eq!(seen, vec![json!(1), json!(2), json!(3)]);
        assert_eq!(reply, Reply::Ok(json!("emitted")));
    }

    #[test]
    fn still_working_arrives_for_a_job_that_makes_progress() {
        let (_dir, socket) = start();
        let (_writer, mut reader) = raw_job(&socket, json!({"do": "slow"}));
        let begun = Instant::now();
        let mut still_working = None;
        loop {
            let frame = Frame::read_from(&mut reader, DEFAULT_SIZE_LIMIT).unwrap();
            match frame.kind {
                Kind::StillWorking => {
                    assert_eq!(frame.number, 1);
                    still_working = Some(begun.elapsed());
                }
                Kind::Done => break,
                _ => {}
            }
        }
        let at = still_working.expect("a still working frame");
        assert!(at >= Duration::from_secs(9), "{at:?}");
    }

    #[test]
    fn dropped_connection_stops_that_job_only() {
        let (dir, socket) = start();
        let (writer, mut reader) = raw_job(&socket, json!({"do": "wait"}));
        let received = Frame::read_from(&mut reader, DEFAULT_SIZE_LIMIT).unwrap();
        assert_eq!(received.kind, Kind::Received);
        drop(writer);
        drop(reader);
        let deadline = Instant::now() + Duration::from_secs(5);
        while !WAIT_STOPPED.load(Ordering::SeqCst) {
            assert!(Instant::now() < deadline, "the job never saw stopping()");
            sleep(Duration::from_millis(20));
        }
        assert!(matches!(
            send(&socket, BUILD_ID, json!({})).unwrap(),
            Reply::Ok(_)
        ));
        let log = fs::read_to_string(dir.join("echo/logs/echo.log")).unwrap();
        assert_eq!(log.matches("nobody was waiting").count(), 1, "{log}");
    }

    #[test]
    fn stop_switch_ends_the_visit_and_the_crate_sees_nobody_waiting() {
        let (dir, _socket) = start();
        let paths = CratePaths::new(&dir, "echo").unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let flip = stop.clone();
        std::thread::spawn(move || {
            sleep(Duration::from_millis(300));
            flip.store(true, Ordering::SeqCst);
        });
        let begun = Instant::now();
        let result = send_job_restarting(
            &paths,
            "test",
            "job-1",
            json!({"do": "wait_for_stop_switch"}),
            true,
            &stop,
            &|| panic!("must not restart"),
            &mut |_| {},
            &mut |_| {},
        );
        assert_eq!(result.unwrap_err(), "stopped");
        assert!(
            begun.elapsed() < Duration::from_secs(2),
            "{:?}",
            begun.elapsed()
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        while !SWITCH_STOPPED.load(Ordering::SeqCst) {
            assert!(Instant::now() < deadline, "the job never saw stopping()");
            sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn visitor_warns_once_when_the_crate_is_silent() {
        let (dir, _socket) = start();
        let paths = CratePaths::new(&dir, "echo").unwrap();
        let mut warnings = Vec::new();
        let reply = send_job_streaming(
            &paths,
            "test",
            "job-1",
            json!({"do": "quiet"}),
            false,
            &mut |_| {},
            &mut |warning| warnings.push(warning.to_string()),
        )
        .unwrap();
        assert_eq!(reply, Reply::Ok(json!("quiet done")));
        assert_eq!(warnings, vec!["yellow: no progress for 11 s"]);
    }
}
