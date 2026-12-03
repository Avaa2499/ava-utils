use super::*;
use au_core::{Level, TestCtx};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::thread;
use std::time::Duration;
use tempfile::TempDir;

static SCRIPT_ACCESS: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn locked_run(request: Request, ctx: &mut TestCtx<Response>) -> Result<Response, Error> {
    let _access = SCRIPT_ACCESS.lock().unwrap_or_else(|e| e.into_inner());
    run(request, ctx)
}

fn scratch() -> (TempDir, TestCtx<Response>) {
    let dir = tempfile::tempdir().unwrap();
    let ctx = TestCtx::new(dir.path());
    (dir, ctx)
}

fn script(ctx: &mut TestCtx<Response>, setting: &str, body: &str) {
    let path = ctx.data_dir.join(setting);
    let _access = SCRIPT_ACCESS.lock().unwrap_or_else(|e| e.into_inner());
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

fn endpoint<const N: usize>(
    ctx: &mut TestCtx<Response>,
    replies: [&'static [u8]; N],
) -> thread::JoinHandle<()> {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    ctx.settings.insert(
        "speed_url".into(),
        format!("http://{}/test", listener.local_addr().unwrap()),
    );
    thread::spawn(move || {
        for reply in replies {
            let mut stream = accept_request(&listener);
            stream.write_all(reply).unwrap();
        }
    })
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
    assert_eq!(
        locked_run(Request::Watch, &mut ctx).unwrap(),
        Response::Stopped
    );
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
    assert_eq!(
        locked_run(Request::Watch, &mut ctx).unwrap(),
        Response::Stopped
    );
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
        matches!(locked_run(Request::Watch, &mut ctx), Err(Error::NetworkManager(message))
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
        matches!(locked_run(Request::Watch, &mut ctx), Err(Error::NetworkManager(message))
        if message == "unavailable")
    );
}

#[test]
fn reports_missing_executable() {
    let (dir, mut ctx) = scratch();
    ctx = ctx.with_setting("nmcli_path", dir.path().join("missing").to_str().unwrap());
    assert!(
        matches!(locked_run(Request::Watch, &mut ctx), Err(Error::Io(error))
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
    ] {
        let mut attempt = TestCtx::new(&ctx.data_dir).with_setting(setting, value);
        assert!(
            matches!(locked_run(request, &mut attempt), Err(Error::Setting(name)) if name == setting)
        );
    }
}

#[test]
fn speed_downloads_twice_for_same_job_id_without_writing_files() {
    let (dir, mut ctx) = scratch();
    ctx = ctx.with_job_id("repeated-speed-test");
    let server = endpoint(
        &mut ctx,
        [
            b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello",
            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nhi",
        ],
    );
    for expected_bytes in [5, 2] {
        assert!(matches!(
            locked_run(Request::Speed, &mut ctx).unwrap(),
            Response::Speed {
                bytes,
                bits_per_second: 1..,
                ..
            } if bytes == expected_bytes
        ));
        assert!(fs::read_dir(dir.path()).unwrap().next().is_none());
    }
    server.join().unwrap();
}

#[test]
fn speed_reports_failed_transfer() {
    let (_dir, mut ctx) = scratch();
    let server = endpoint(
        &mut ctx,
        [b"HTTP/1.1 503 Unavailable\r\nContent-Length: 0\r\n\r\n"],
    );
    assert!(
        matches!(locked_run(Request::Speed, &mut ctx), Err(Error::Transfer(message)) if message.contains("503"))
    );
    server.join().unwrap();
}
