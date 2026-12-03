use super::*;
use au_core::TestCtx;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Instant, SystemTime};

const HOURLY: &str = r#"{"hourly":{"time":[1796306400,1796310000],"temperature_2m":[9.25,null],"rain":[0.4,null],"precipitation_probability":[80,null],"weather_code":[61,null]}}"#;
const COORDINATES: &str = "51.5, -0.12";
const LOCAL_ONLY: &str = "http://127.0.0.1:0";

struct Scratch(TestCtx<Response>);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("au-weather-{}-{id}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => {
                    return Self(
                        TestCtx::new(path)
                            .with_setting("forecast_url", LOCAL_ONLY)
                            .with_setting("geocoding_url", LOCAL_ONLY),
                    );
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("create test folder: {error}"),
            }
        }
    }

    fn set(&mut self, name: &str, value: &str) {
        self.0.settings.insert(name.into(), value.into());
    }

    fn call(&mut self, place: &str, days: Option<u64>) -> Result<Response, Error> {
        run(
            Request::Forecast {
                place: place.into(),
                days,
            },
            &mut self.0,
        )
    }

    fn server(&mut self, setting: &str, responses: Vec<(u16, String)>) -> JoinHandle<Vec<String>> {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        self.set(
            setting,
            &format!("http://{}/", listener.local_addr().unwrap()),
        );
        thread::spawn(move || {
            let mut requests = Vec::new();
            for (status, body) in responses {
                let deadline = Instant::now() + Duration::from_secs(3);
                let mut stream = loop {
                    match listener.accept() {
                        Ok((stream, _)) => break stream,
                        Err(error)
                            if error.kind() == io::ErrorKind::WouldBlock
                                && Instant::now() < deadline =>
                        {
                            thread::sleep(Duration::from_millis(5));
                        }
                        Err(error) => panic!("accept test request: {error}"),
                    }
                };
                stream
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut reader = BufReader::new(&mut stream);
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                requests.push(line);
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                        break;
                    }
                }
                if status == 0 {
                    thread::sleep(Duration::from_millis(1300));
                    continue;
                }
                write!(
                    stream,
                    "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                )
                .unwrap();
                stream.write_all(body.as_bytes()).unwrap();
            }
            requests
        })
    }

    fn forecast_server(&mut self) -> JoinHandle<Vec<String>> {
        self.server("forecast_url", vec![(200, HOURLY.into())])
    }

    fn job(&self) -> std::path::PathBuf {
        self.0.data_dir.join("jobs").join(jobs::key(&self.0.job_id))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0.data_dir).unwrap();
    }
}

fn age(path: &Path, seconds: u64) {
    File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(seconds))
        .unwrap();
}

#[test]
fn fetches_coordinates_and_returns_hourly_readings() {
    let mut scratch = Scratch::new();
    let server = scratch.forecast_server();
    let reply = scratch.call(COORDINATES, None).unwrap();
    let requests = server.join().unwrap();
    assert!(requests[0].starts_with("GET /v1/forecast?"));
    for param in [
        "latitude=51.5",
        "longitude=-0.12",
        "forecast_days=7",
        "timeformat=unixtime",
    ] {
        assert!(requests[0].contains(param));
    }
    assert_eq!(reply.place, COORDINATES);
    assert_eq!(
        reply.hourly[0],
        Hour {
            time_ms: 1_796_306_400_000,
            temperature_c: Some(9.25),
            rain_mm: Some(0.4),
            precipitation_probability_percent: Some(80),
            weather_code: Some(61),
        }
    );
    assert_eq!(reply.hourly[1].rain_mm, None);
    assert!(scratch.0.progress_calls >= 5);
    assert!(scratch.0.emitted.is_empty());
}

#[test]
fn geocodes_a_qualified_town_and_sends_the_requested_days() {
    let mut scratch = Scratch::new();
    let geo = scratch.server(
        "geocoding_url",
        vec![(
            200,
            r#"{"results":[{"latitude":48.85,"longitude":2.35}]}"#.into(),
        )],
    );
    let forecast = scratch.forecast_server();
    let reply = scratch.call("  Paris, France  ", Some(16)).unwrap();
    let geo_request = &geo.join().unwrap()[0];
    assert!(geo_request.starts_with("GET /v1/search?"));
    assert!(geo_request.contains("name=Paris%2C%20France"));
    assert!(geo_request.contains("count=1"));
    let forecast_request = &forecast.join().unwrap()[0];
    for param in ["latitude=48.85", "longitude=2.35", "forecast_days=16"] {
        assert!(forecast_request.contains(param));
    }
    assert_eq!(reply.place, "Paris, France");
}

#[test]
fn replays_completed_job_and_fetches_for_new_job_id() {
    let mut scratch = Scratch::new();
    scratch.0.job_id = "../duplicate".into();
    let server = scratch.server(
        "forecast_url",
        vec![(200, HOURLY.into()), (200, HOURLY.replace("9.25", "10.5"))],
    );
    let first = scratch.call(COORDINATES, Some(1)).unwrap();
    assert_eq!(scratch.call(COORDINATES, Some(1)).unwrap(), first);
    scratch.0.job_id = "new".into();
    let fresh = scratch.call(COORDINATES, Some(1)).unwrap();
    assert_eq!(fresh.hourly[0].temperature_c, Some(10.5));
    assert_eq!(server.join().unwrap().len(), 2);
}

#[test]
fn prunes_an_expired_job_and_fetches_again() {
    let mut scratch = Scratch::new();
    scratch.set("job_memory_days", "2");
    let first_server = scratch.forecast_server();
    scratch.call(COORDINATES, None).unwrap();
    first_server.join().unwrap();
    age(&scratch.job(), 2 * 86_400 + 1);
    let second_server = scratch.forecast_server();
    scratch.call(COORDINATES, None).unwrap();
    assert_eq!(second_server.join().unwrap().len(), 1);
}

#[test]
fn removes_only_old_temps_from_data_and_jobs() {
    let mut scratch = Scratch::new();
    let jobs = scratch.0.data_dir.join("jobs");
    fs::create_dir(&jobs).unwrap();
    for folder in [&scratch.0.data_dir, &jobs] {
        for name in [".reply.tmp-old", ".reply.tmp-young", "other.txt"] {
            fs::write(folder.join(name), "").unwrap();
        }
        age(&folder.join(".reply.tmp-old"), 3601);
        age(&folder.join("other.txt"), 3601);
    }
    assert!(matches!(
        scratch.call("", None),
        Err(Error::InvalidPlace(_))
    ));
    for folder in [&scratch.0.data_dir, &jobs] {
        assert!(!folder.join(".reply.tmp-old").exists());
        assert!(folder.join(".reply.tmp-young").is_file());
        assert!(folder.join("other.txt").is_file());
    }
    assert_eq!(
        scratch
            .0
            .logs
            .iter()
            .filter(|line| line.level == Level::Info)
            .count(),
        2
    );
}

#[test]
fn rejects_invalid_settings() {
    let mut scratch = Scratch::new();
    for (name, value) in [
        ("forecast_url", "api.open-meteo.com"),
        ("geocoding_url", "ftp://example.com"),
        ("timeout_secs", "0"),
        ("job_memory_days", "18446744073709551615"),
    ] {
        scratch.set(name, value);
        assert!(matches!(
            scratch.call(COORDINATES, None),
            Err(Error::InvalidSetting { name: actual, value: invalid })
                if actual == name && invalid == value
        ));
        match name {
            "forecast_url" | "geocoding_url" => scratch.set(name, LOCAL_ONLY),
            _ => {
                scratch.0.settings.remove(name);
            }
        }
    }
}

#[test]
fn rejects_invalid_places_and_days() {
    let mut scratch = Scratch::new();
    for place in [" ", "91,0", "0,-181", "NaN,0", "New\nTown"] {
        assert!(matches!(
            scratch.call(place, None),
            Err(Error::InvalidPlace(_))
        ));
    }
    for days in [0, 17, u64::MAX] {
        assert!(
            matches!(scratch.call(COORDINATES, Some(days)), Err(Error::InvalidDays(actual)) if actual == days)
        );
    }
}

#[test]
fn reports_an_unknown_town() {
    let mut scratch = Scratch::new();
    let geo = scratch.server("geocoding_url", vec![(200, "{}".into())]);
    assert!(
        matches!(scratch.call("Mystery Town", None), Err(Error::TownNotFound(town)) if town == "Mystery Town")
    );
    geo.join().unwrap();
    assert!(!scratch.job().exists());
}

#[test]
fn reports_http_errors() {
    let mut scratch = Scratch::new();
    let server = scratch.server("forecast_url", vec![(503, String::new())]);
    assert!(
        matches!(scratch.call(COORDINATES, None), Err(Error::Http(error)) if matches!(*error, ureq::Error::StatusCode(503)))
    );
    server.join().unwrap();
}

#[test]
fn applies_the_http_timeout() {
    let mut scratch = Scratch::new();
    scratch.set("timeout_secs", "1");
    let server = scratch.server("forecast_url", vec![(0, String::new())]);
    assert!(
        matches!(scratch.call(COORDINATES, None), Err(Error::Http(error)) if matches!(*error, ureq::Error::Timeout(_)))
    );
    server.join().unwrap();
}

#[test]
fn reports_invalid_json_and_misaligned_hourly_data() {
    let mut scratch = Scratch::new();
    let server = scratch.server(
        "forecast_url",
        vec![
            (200, "not JSON".into()),
            (200, HOURLY.replace("[0.4,null]", "[0.4]")),
            (200, HOURLY.replace("1796306400", "9223372036854775807")),
        ],
    );
    assert!(matches!(
        scratch.call(COORDINATES, None),
        Err(Error::Json(_))
    ));
    for _ in 0..2 {
        assert!(matches!(
            scratch.call(COORDINATES, None),
            Err(Error::InvalidReply(_))
        ));
    }
    server.join().unwrap();
}

#[test]
fn honors_stop_before_downloading() {
    let mut scratch = Scratch::new();
    scratch.0.stop_after_emits = Some(0);
    assert!(matches!(
        scratch.call(COORDINATES, None),
        Err(Error::Stopped)
    ));
    assert!(!scratch.job().exists());
}

#[test]
fn reports_an_interrupted_job_without_making_a_request() {
    let mut scratch = Scratch::new();
    fs::create_dir(scratch.0.data_dir.join("jobs")).unwrap();
    fs::write(scratch.job(), "").unwrap();
    assert!(matches!(
        scratch.call(COORDINATES, None),
        Err(Error::InterruptedJob)
    ));
}

#[test]
fn reports_io_failure_in_the_job_folder() {
    let mut scratch = Scratch::new();
    fs::write(scratch.0.data_dir.join("jobs"), "").unwrap();
    assert!(matches!(scratch.call(COORDINATES, None), Err(Error::Io(_))));
}
