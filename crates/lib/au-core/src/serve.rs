//! The crate side (`serve`) and the visitor side (`send_job`) of a crate's socket.

use std::fs;
use std::io::{self, BufReader};
use std::os::unix::net::{UnixListener, UnixStream};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::thread::sleep;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::frame::{BUILD_ID, DEFAULT_SIZE_LIMIT, Frame, FrameError, Kind};
use crate::locks::{CratePaths, START_TIMEOUT, take_alive_lock};
use crate::{CrateAdapter, Level, RealCtx, append_log};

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
    log(&paths.crate_dir, adapter.name(), Level::Info, "started");
    serve_listener(adapter, install, &listener);
    Ok(())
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
    let mut writer = stream.try_clone()?;
    let mut reader = BufReader::new(stream);

    let hello = Frame::read_from(&mut reader, DEFAULT_SIZE_LIMIT)?;
    let peer = match hello.check_hello() {
        Ok(peer) => peer,
        Err(error) => {
            let reason = error.to_string().into_bytes();
            let _ = Frame::new(Kind::Goodbye, 0, reason).write_to(&mut writer, DEFAULT_SIZE_LIMIT);
            return Err(error);
        }
    };
    Frame::hello(adapter.name()).write_to(&mut writer, DEFAULT_SIZE_LIMIT)?;

    loop {
        let frame = Frame::read_from(&mut reader, DEFAULT_SIZE_LIMIT)?;
        match frame.kind {
            Kind::Data => {
                Frame::new(Kind::Received, frame.number, Vec::new())
                    .write_to(&mut writer, DEFAULT_SIZE_LIMIT)?;
                let reply = run_job(adapter, install, &peer, &frame);
                let mut payload = serde_json::to_vec(&reply).expect("reply serializes");
                if payload.len() > DEFAULT_SIZE_LIMIT {
                    let too_big = Reply::Error(format!(
                        "result is {} bytes, over the size limit of {DEFAULT_SIZE_LIMIT}",
                        payload.len()
                    ));
                    payload = serde_json::to_vec(&too_big).expect("reply serializes");
                }
                Frame::new(Kind::Done, frame.number, payload)
                    .write_to(&mut writer, DEFAULT_SIZE_LIMIT)?;
            }
            Kind::Goodbye => return Ok(()),
            _ => {}
        }
    }
}

fn run_job(adapter: &'static dyn CrateAdapter, install: &Path, peer: &str, frame: &Frame) -> Reply {
    let job: Job = match frame
        .data_bytes()
        .map_err(|e| e.to_string())
        .and_then(|bytes| serde_json::from_slice(bytes).map_err(|e| e.to_string()))
    {
        Ok(job) => job,
        Err(error) => return Reply::Error(format!("bad job: {error}")),
    };
    let mut ctx = match RealCtx::new(install, adapter.name(), &job.job_id) {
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
    match catch_unwind(AssertUnwindSafe(|| adapter.run(job.request, &mut ctx))) {
        Ok(Ok(value)) => Reply::Ok(value),
        Ok(Err(message)) => Reply::Error(message),
        Err(_) => {
            log(&crate_dir, adapter.name(), Level::Red, "job panicked");
            Reply::Error("the crate panicked while running the job".into())
        }
    }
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
pub fn send_job(
    paths: &CratePaths,
    visitor: &str,
    job_id: &str,
    request: Value,
) -> Result<Reply, String> {
    send_job_as_build(&paths.socket, visitor, BUILD_ID, job_id, request)
}

/// [`send_job`] with an explicit build id (for tests of the build-id check).
pub fn send_job_as_build(
    socket: &Path,
    visitor: &str,
    build: &str,
    job_id: &str,
    request: Value,
) -> Result<Reply, String> {
    let stream = connect_retry(socket)?;
    let mut writer = stream.try_clone().map_err(|e| e.to_string())?;
    let mut reader = BufReader::new(stream);
    let err = |e: FrameError| e.to_string();

    Frame::hello_with_build(visitor, build)
        .write_to(&mut writer, DEFAULT_SIZE_LIMIT)
        .map_err(err)?;
    let answer = Frame::read_from(&mut reader, DEFAULT_SIZE_LIMIT).map_err(err)?;
    if answer.kind == Kind::Goodbye {
        return Err(format!(
            "crate refused the connection: {}",
            String::from_utf8_lossy(&answer.payload)
        ));
    }
    answer.check_hello().map_err(err)?;

    let job = serde_json::to_vec(&Job {
        job_id: job_id.to_string(),
        request,
    })
    .map_err(|e| e.to_string())?;
    let number = 1;
    Frame::data(number, &job)
        .write_to(&mut writer, DEFAULT_SIZE_LIMIT)
        .map_err(err)?;

    loop {
        let frame = Frame::read_from(&mut reader, DEFAULT_SIZE_LIMIT).map_err(err)?;
        match frame.kind {
            Kind::Done if frame.number == number => {
                let reply = serde_json::from_slice(&frame.payload)
                    .map_err(|e| format!("bad reply: {e}"))?;
                let _ = Frame::new(Kind::Goodbye, 0, Vec::new())
                    .write_to(&mut writer, DEFAULT_SIZE_LIMIT);
                return Ok(reply);
            }
            Kind::Goodbye => return Err("crate said goodbye before it was done".into()),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
                Some("big") => Ok(json!("x".repeat(DEFAULT_SIZE_LIMIT))),
                _ => Ok(json!({"job": crate::Ctx::<()>::job_id(ctx), "request": request})),
            }
        }
    }

    static ECHO: Echo = Echo;

    fn start() -> (PathBuf, PathBuf) {
        static N: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "au-serve-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        let paths = CratePaths::new(&dir, "echo").unwrap();
        fs::create_dir_all(&paths.run_dir).unwrap();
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

    #[test]
    fn oversized_result_is_an_error_reply() {
        let (_dir, socket) = start();
        let reply = send(&socket, BUILD_ID, json!({"do": "big"})).unwrap();
        assert!(matches!(reply, Reply::Error(m) if m.contains("size limit")));
    }

    #[test]
    fn oversized_job_is_refused_by_the_sender() {
        let (_dir, socket) = start();
        let error = send(&socket, BUILD_ID, json!("x".repeat(DEFAULT_SIZE_LIMIT))).unwrap_err();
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
}
