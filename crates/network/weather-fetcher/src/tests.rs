//! Tests against a tiny local HTTP server; never the real internet.

use super::*;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;

/// Answers each connection with the next scripted (status, JSON body) and records
/// each request line. Returns the base URL and the recorded request lines.
fn serve(replies: Vec<(u16, &'static str)>) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr = listener.local_addr().expect("addr");
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen2 = Arc::clone(&seen);
    thread::spawn(move || {
        for (code, body) in replies {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            let mut first = String::new();
            let _ = reader.read_line(&mut first);
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
            }
            seen2.lock().expect("lock").push(first.trim().to_string());
            let reply = format!(
                "HTTP/1.1 {code} X\r\nContent-Type: application/json\r\n\
                 Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(reply.as_bytes());
        }
    });
    (format!("http://{addr}"), seen)
}

fn service(base: &str) -> Service {
    Service {
        forecast_base_url: format!("{base}/"),
        geocoding_base_url: base.to_string(),
        timeout: Duration::from_secs(5),
    }
}

const FORECAST: &str = r#"{
  "latitude": 52.52, "longitude": 13.42, "timezone": "Europe/Berlin",
  "hourly_units": {"temperature_2m": "°C"},
  "hourly": {
    "time": ["2026-12-03T00:00", "2026-12-03T01:00"],
    "temperature_2m": [1.5, null],
    "precipitation": [0.0, 0.4],
    "precipitation_probability": [10, 80],
    "weather_code": [3, 61],
    "wind_speed_10m": [12.3, 14.0]
  },
  "daily": {
    "time": ["2026-12-03"],
    "temperature_2m_max": [4.1],
    "temperature_2m_min": [-0.5],
    "precipitation_sum": [2.2],
    "precipitation_probability_max": [80],
    "weather_code": [61]
  }
}"#;

const BERLIN: &str = r#"{"results":[{"id":1,"name":"Berlin","country":"Germany",
  "latitude":52.52437,"longitude":13.41053,"timezone":"Europe/Berlin"}],"generationtime_ms":0.5}"#;

#[test]
fn forecast_for_coordinates() {
    let (base, seen) = serve(vec![(200, FORECAST)]);
    let req = ForecastRequest {
        place: Place::Coordinates {
            latitude: 52.52,
            longitude: 13.41,
        },
        days: 1,
        service: service(&base),
    };
    let f = fetch_forecast(&req).expect("forecast");
    assert_eq!(f.place.name, None);
    assert_eq!(f.place.timezone, "Europe/Berlin");
    assert_eq!(f.hours.len(), 2);
    assert_eq!(f.hours[0].temperature_c, Some(1.5));
    assert_eq!(f.hours[1].temperature_c, None);
    assert_eq!(f.hours[1].precipitation_mm, Some(0.4));
    assert_eq!(f.hours[1].precipitation_probability_pct, Some(80.0));
    assert_eq!(f.hours[1].weather_code, Some(61));
    assert_eq!(f.days.len(), 1);
    assert_eq!(f.days[0].date, "2026-12-03");
    assert_eq!(f.days[0].temperature_min_c, Some(-0.5));

    let seen = seen.lock().expect("lock");
    assert_eq!(seen.len(), 1);
    assert!(seen[0].starts_with("GET /v1/forecast?latitude=52.52&longitude=13.41&"));
    assert!(seen[0].contains("forecast_days=1"));
    assert!(seen[0].contains("timezone=auto"));
}

#[test]
fn forecast_for_town_geocodes_first() {
    let (base, seen) = serve(vec![(200, BERLIN), (200, FORECAST)]);
    let req = ForecastRequest {
        place: Place::Town(" São Paulo ".into()),
        days: 3,
        service: service(&base),
    };
    let f = fetch_forecast(&req).expect("forecast");
    assert_eq!(f.place.name.as_deref(), Some("Berlin"));
    assert_eq!(f.place.country.as_deref(), Some("Germany"));

    let seen = seen.lock().expect("lock");
    assert!(seen[0].starts_with("GET /v1/search?name=S%C3%A3o%20Paulo&count=1"));
    assert!(seen[1].contains("latitude=52.52437&longitude=13.41053"));
    assert!(seen[1].contains("forecast_days=3"));
}

#[test]
fn unknown_town() {
    let (base, _) = serve(vec![(200, r#"{"generationtime_ms":0.1}"#)]);
    let req = ForecastRequest {
        place: Place::Town("Nowhereville".into()),
        days: 1,
        service: service(&base),
    };
    assert_eq!(
        fetch_forecast(&req),
        Err(WeatherError::PlaceNotFound("Nowhereville".into()))
    );
}

#[test]
fn service_error_carries_reason() {
    let (base, _) = serve(vec![(400, r#"{"error":true,"reason":"Latitude bad"}"#)]);
    let req = ForecastRequest {
        place: Place::Coordinates {
            latitude: 0.0,
            longitude: 0.0,
        },
        days: 1,
        service: service(&base),
    };
    assert_eq!(
        fetch_forecast(&req),
        Err(WeatherError::Status {
            code: 400,
            reason: "Latitude bad".into()
        })
    );
}

#[test]
fn garbage_answer_is_bad_response() {
    let (base, _) = serve(vec![(200, "not json")]);
    let req = ForecastRequest {
        place: Place::Coordinates {
            latitude: 0.0,
            longitude: 0.0,
        },
        days: 1,
        service: service(&base),
    };
    assert!(matches!(
        fetch_forecast(&req),
        Err(WeatherError::BadResponse(_))
    ));
}

#[test]
fn unreachable_service_is_network_error() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let base = format!("http://{}", listener.local_addr().expect("addr"));
    drop(listener);
    let req = ForecastRequest {
        place: Place::Coordinates {
            latitude: 0.0,
            longitude: 0.0,
        },
        days: 1,
        service: service(&base),
    };
    assert!(matches!(
        fetch_forecast(&req),
        Err(WeatherError::Network(_))
    ));
}

#[test]
fn rejects_bad_input_without_asking() {
    let svc = service("http://127.0.0.1:1");
    let mk = |place, days| ForecastRequest {
        place,
        days,
        service: svc.clone(),
    };
    assert_eq!(
        fetch_forecast(&mk(Place::Town("  ".into()), 1)),
        Err(WeatherError::EmptyTown)
    );
    let ok_place = Place::Coordinates {
        latitude: 0.0,
        longitude: 0.0,
    };
    assert_eq!(
        fetch_forecast(&mk(ok_place.clone(), 0)),
        Err(WeatherError::InvalidDays(0))
    );
    assert_eq!(
        fetch_forecast(&mk(ok_place, 17)),
        Err(WeatherError::InvalidDays(17))
    );
    for (latitude, longitude) in [(91.0, 0.0), (0.0, -181.0), (f64::NAN, 0.0)] {
        assert_eq!(
            fetch_forecast(&mk(
                Place::Coordinates {
                    latitude,
                    longitude
                },
                1
            )),
            Err(WeatherError::InvalidCoordinates)
        );
    }
}

#[test]
fn encodes_query_values() {
    assert_eq!(encode_query("New York"), "New%20York");
    assert_eq!(encode_query("a&b=c"), "a%26b%3Dc");
    assert_eq!(encode_query("Zürich"), "Z%C3%BCrich");
}
