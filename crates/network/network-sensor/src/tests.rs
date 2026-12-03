use super::*;
use au_core::{Level, TestCtx};
use std::fs::{self, File, FileTimes};
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::thread;
use std::time::{Duration, SystemTime};
use tempfile::TempDir;

fn scratch() -> (TempDir, TestCtx<Response>) {
    let dir = tempfile::tempdir().unwrap();
    let ctx = TestCtx::new(dir.path());
    (dir, ctx)
}

fn script(ctx: &mut TestCtx<Response>, setting: &str, body: &str) {
    let path = ctx.data_dir.join(setting);
    fs::write(&path, format!("#!/bin/sh\n{body}")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    ctx.settings
        .insert(setting.into(), path.to_str().unwrap().into());
}

fn accept_request(listener: &TcpListener) -> TcpStream {
    let (stream, _) = listener.accept().unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut reader = BufReader::new(&stream);
    loop {
        let mut line = String::new();
        assert_ne!(reader.read_line(&mut line).unwrap(), 0);
        if line == "\r\n" {
            break;
        }
    }
    stream
}

fn endpoint(ctx: &mut TestCtx<Response>, reply: &'static [u8]) -> thread::JoinHandle<TcpListener> {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    ctx.settings.insert(
        "speed_url".into(),
        format!("http://{}/test", listener.local_addr().unwrap()),
    );
    thread::spawn(move || {
        let mut stream = accept_request(&listener);
        stream.write_all(reply).unwrap();
        listener
    })
}

fn mark_old(path: &Path, seconds: u64) {
    File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_times(FileTimes::new().set_modified(SystemTime::now() - Duration::from_secs(seconds)))
        .unwrap();
}

#[test]
fn reports_initial_state_and_changes_with_wired_and_wifi_speeds() {
    let (_dir, mut ctx) = scratch();
    let net = ctx.data_dir.join("net");
    fs::create_dir_all(net.join("eth0")).unwrap();
    fs::write(net.join("eth0/speed"), "2500\n").unwrap();
    ctx = ctx.with_setting("sys_net_path", net.to_str().unwrap());
    script(
        &mut ctx,
        "iw_path",
        r#"
        test "$*" = "dev wlan0 link" || exit 1
        printf '\ttx bitrate: 866.7 MBit/s MCS 9\n'
    "#,
    );
    script(
        &mut ctx,
        "nmcli_path",
        r#"
        case "$3" in
            monitor) echo changed ;;
            networking)
                if [ -f "$0.read" ]; then echo none
                else touch "$0.read"; echo full; fi ;;
            -t) printf 'eth0:ethernet:connected\nwlan0:wifi:connected\nlo:loopback:connected\n' ;;
            *) exit 1 ;;
        esac
    "#,
    );
    ctx.stop_after_emits = Some(2);
    assert_eq!(run(Request::Watch, &mut ctx).unwrap(), Response::Stopped);
    let links = vec![
        Link {
            interface: "eth0".into(),
            kind: LinkKind::Wired,
            bits_per_second: Some(2_500_000_000),
        },
        Link {
            interface: "wlan0".into(),
            kind: LinkKind::WiFi,
            bits_per_second: Some(866_700_000),
        },
    ];
    assert_eq!(
        ctx.emitted,
        [true, false].map(|online| Response::State {
            online: Some(online),
            links: links.clone(),
            warnings: vec![],
        }),
    );
    assert!(ctx.progress_calls >= 9);
}

#[test]
fn watch_reports_unknown_state_and_unreadable_links() {
    let (_dir, mut ctx) = scratch();
    let missing = ctx.data_dir.join("missing");
    ctx = ctx.with_setting("sys_net_path", missing.to_str().unwrap());
    script(
        &mut ctx,
        "nmcli_path",
        r#"
        case "$3" in
            monitor) exit 0 ;;
            networking) echo unknown ;;
            -t) printf 'missing:ethernet:connected\nbad row\n' ;;
        esac
    "#,
    );
    ctx.stop_after_emits = Some(1);
    assert_eq!(run(Request::Watch, &mut ctx).unwrap(), Response::Stopped);
    let Response::State {
        online,
        links,
        warnings,
    } = &ctx.emitted[0]
    else {
        panic!("expected state");
    };
    assert_eq!(*online, None);
    assert_eq!(links[0].bits_per_second, None);
    assert_eq!(warnings.len(), 2);
    assert!(ctx.logs.iter().all(|line| line.level == Level::Yellow));
}

#[test]
fn reports_monitor_exit() {
    let (_dir, mut ctx) = scratch();
    script(
        &mut ctx,
        "nmcli_path",
        r#"
        if [ "$3" = networking ]; then echo portal; fi
    "#,
    );
    assert!(
        matches!(run(Request::Watch, &mut ctx), Err(Error::NetworkManager(message))
        if message.contains("monitor exited"))
    );
    assert_eq!(
        ctx.emitted,
        [Response::State {
            online: Some(false),
            links: vec![],
            warnings: vec![]
        }]
    );
}

#[test]
fn reports_networkmanager_query_failure() {
    let (_dir, mut ctx) = scratch();
    script(&mut ctx, "nmcli_path", "echo unavailable >&2\nexit 1\n");
    assert!(
        matches!(run(Request::Watch, &mut ctx), Err(Error::NetworkManager(message))
        if message == "unavailable")
    );
}

#[test]
fn reports_missing_executable() {
    let (dir, mut ctx) = scratch();
    ctx = ctx.with_setting("nmcli_path", dir.path().join("missing").to_str().unwrap());
    assert!(
        matches!(run(Request::Watch, &mut ctx), Err(Error::Io(error))
        if error.kind() == io::ErrorKind::NotFound)
    );
}

#[test]
fn rejects_invalid_settings() {
    let (_dir, ctx) = scratch();
    for (request, setting, value) in [
        (Request::Watch, "nmcli_path", "relative"),
        (Request::Watch, "iw_path", ""),
        (Request::Watch, "sys_net_path", "relative"),
        (Request::Speed, "speed_url", "file:///tmp/data"),
        (Request::Speed, "job_memory_days", "0"),
        (Request::Speed, "job_memory_days", "18446744073709551615"),
    ] {
        let mut attempt = TestCtx::new(&ctx.data_dir).with_setting(setting, value);
        assert!(matches!(run(request, &mut attempt), Err(Error::Setting(name)) if name == setting));
    }
}

#[test]
fn deletes_only_old_temp_files_and_logs_each_removal() {
    let (_dir, mut ctx) = scratch();
    let jobs = ctx.data_dir.join("jobs");
    fs::create_dir(&jobs).unwrap();
    let old = ctx.data_dir.join(".x.tmp-old");
    let old_job = jobs.join(".x.tmp-old");
    let young = ctx.data_dir.join(".x.tmp-young");
    let other = ctx.data_dir.join("x.tmp-old");
    for path in [&old, &old_job, &young, &other] {
        fs::write(path, "").unwrap();
    }
    for path in [&old, &old_job, &other] {
        mark_old(path, 7_200);
    }
    ctx.stop_after_emits = Some(0);
    assert_eq!(run(Request::Watch, &mut ctx).unwrap(), Response::Stopped);
    assert!(!old.exists());
    assert!(!old_job.exists());
    assert!(young.exists());
    assert!(other.exists());
    assert_eq!(ctx.logs.len(), 2);
    assert!(ctx.logs.iter().all(|line| line.level == Level::Info));
}

#[test]
fn speed_records_and_replays_result_without_another_transfer() {
    let (_dir, mut ctx) = scratch();
    let server = endpoint(
        &mut ctx,
        b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello",
    );
    let first = run(Request::Speed, &mut ctx).unwrap();
    assert!(matches!(
        first,
        Response::Speed {
            bytes: 5,
            bits_per_second: 1..,
            ..
        }
    ));
    let listener = server.join().unwrap();
    assert_eq!(run(Request::Speed, &mut ctx).unwrap(), first);
    listener.set_nonblocking(true).unwrap();
    assert!(matches!(listener.accept(), Err(error) if error.kind() == io::ErrorKind::WouldBlock));
}

#[test]
fn speed_replays_failed_transfer() {
    let (_dir, mut ctx) = scratch();
    let server = endpoint(
        &mut ctx,
        b"HTTP/1.1 503 Unavailable\r\nContent-Length: 0\r\n\r\n",
    );
    let first = run(Request::Speed, &mut ctx).unwrap_err();
    assert!(matches!(&first, Error::Transfer(message) if message.contains("503")));
    drop(server.join().unwrap());
    assert_eq!(
        run(Request::Speed, &mut ctx).unwrap_err().to_string(),
        first.to_string()
    );
}

#[test]
fn interrupted_speed_job_is_never_sent_again() {
    let (_dir, mut ctx) = scratch();
    let server = endpoint(&mut ctx, b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\n\r\na");
    run(Request::Speed, &mut ctx).unwrap();
    drop(server.join().unwrap());
    let folder = ctx.data_dir.join("jobs");
    let record = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.extension().is_some_and(|extension| extension == "job"))
        .unwrap();
    fs::write(&record, "started").unwrap();
    assert!(matches!(
        run(Request::Speed, &mut ctx),
        Err(Error::Interrupted)
    ));
    fs::write(record, "invalid").unwrap();
    assert!(
        matches!(run(Request::Speed, &mut ctx), Err(Error::Io(error))
        if error.kind() == io::ErrorKind::InvalidData)
    );
}

#[test]
fn expires_records_using_configured_retention() {
    let (_dir, ctx) = scratch();
    let mut ctx = ctx.with_setting("job_memory_days", "1");
    let server = endpoint(&mut ctx, b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\n\r\na");
    run(Request::Speed, &mut ctx).unwrap();
    drop(server.join().unwrap());
    for entry in fs::read_dir(ctx.data_dir.join("jobs")).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|extension| extension == "job") {
            mark_old(&path, 2 * 86_400);
        }
    }
    let server = endpoint(&mut ctx, b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nab");
    assert!(matches!(
        run(Request::Speed, &mut ctx),
        Ok(Response::Speed { bytes: 2, .. })
    ));
    drop(server.join().unwrap());
}
