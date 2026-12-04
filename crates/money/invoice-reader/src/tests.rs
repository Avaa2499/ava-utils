use super::*;
use au_core::TestCtx;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::thread::{self, JoinHandle};

const TEXT: &str = "Corner Shop\n28/02/2024\nTea 2.50\nCake 1.50\nVAT 0.80\nTotal 4.80";

fn sample() -> Value {
    json!({
        "sender": {"value": "Corner Shop", "source": {"line": 1, "quote": "Corner Shop"}},
        "date": {"value": "2024-02-28", "source": {"line": 2, "quote": "28/02/2024"}},
        "items": [
            {
                "description": {"value": "Tea", "source": {"line": 3, "quote": "Tea"}},
                "amount": {"value": {"units": 250, "scale": 2}, "source": {"line": 3, "quote": "2.50"}}
            },
            {
                "description": {"value": "Cake", "source": {"line": 4, "quote": "Cake"}},
                "amount": {"value": {"units": 150, "scale": 2}, "source": {"line": 4, "quote": "1.50"}}
            }
        ],
        "vat": {"value": {"units": 80, "scale": 2}, "source": {"line": 5, "quote": "0.80"}},
        "total": {"value": {"units": 480, "scale": 2}, "source": {"line": 6, "quote": "4.80"}}
    })
}

fn fake(body: String, requests: u8, text: &'static str) -> (String, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let server = thread::spawn(move || {
        for _ in 0..requests {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut reader = BufReader::new(&socket);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            assert_eq!(line.trim_end(), "POST /api/generate HTTP/1.1");
            let mut len = None;
            loop {
                line.clear();
                reader.read_line(&mut line).unwrap();
                if line.trim_end().is_empty() {
                    break;
                }
                if let Some((name, value)) = line.split_once(':')
                    && name.eq_ignore_ascii_case("content-length")
                {
                    len = Some(value.trim().parse().unwrap());
                }
            }
            let mut payload = vec![0; len.unwrap()];
            reader.read_exact(&mut payload).unwrap();
            let payload: Value = serde_json::from_slice(&payload).unwrap();
            assert_eq!(payload["prompt"], text);
            assert_eq!(payload["model"], "test-model");
            assert_eq!(payload["format"], "json");
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        }
    });
    (address, server)
}

fn context(dir: &tempfile::TempDir, address: &str) -> TestCtx<Response> {
    TestCtx::new(dir.path())
        .with_setting("model_address", address)
        .with_setting("model", "test-model")
}

fn read(ctx: &mut TestCtx<Response>) -> Result<Response, Error> {
    run(Request::Read { text: TEXT.into() }, ctx)
}

fn reply(facts: Value) -> String {
    json!({"response": facts.to_string(), "done": true}).to_string()
}

#[test]
fn extracts_facts_with_sources_and_reads_again_for_the_same_id() {
    let dir = tempfile::tempdir().unwrap();
    let (address, server) = fake(reply(sample()), 2, TEXT);
    let mut ctx = context(&dir, &address);
    let response = read(&mut ctx).unwrap();
    assert_eq!(response, read(&mut ctx).unwrap());
    server.join().unwrap();

    assert!(!response.unsure);
    assert!(response.warnings.is_empty());
    assert_eq!(response.total.unwrap().value.units, 480);
    assert_eq!(response.date_ms.unwrap().value, 1_709_078_400_000);
    assert_eq!(response.sender.unwrap().value, "Corner Shop");
    assert_eq!(response.vat.unwrap().source.line, 5);
    assert_eq!(response.items[1].amount.source.quote, "1.50");
    assert_eq!(ctx.progress_calls, 6);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn marks_bad_dates_mismatched_total_and_untraceable_facts_unsure() {
    let dir = tempfile::tempdir().unwrap();
    let mut facts = sample();
    facts["date"]["value"] = json!("2024-02-30");
    facts["sender"]["source"]["quote"] = json!("Different Shop");
    facts["vat"] = Value::Null;
    let (address, server) = fake(reply(facts), 1, TEXT);
    let mut ctx = context(&dir, &address);
    let response = read(&mut ctx).unwrap();
    server.join().unwrap();

    assert!(response.unsure);
    assert!(response.date_ms.is_none());
    assert!(response.sender.is_none());
    assert!(response.vat.is_none());
    assert_eq!(response.warnings.len(), 3);
    assert!(
        response
            .warnings
            .iter()
            .any(|warning| warning.contains("add up"))
    );
    assert_eq!(ctx.logs.len(), 3);
    assert!(ctx.logs.iter().all(|log| log.level == Level::Yellow));
}

#[test]
fn keeps_printed_gross_items_when_vat_is_already_included() {
    let dir = tempfile::tempdir().unwrap();
    let mut facts = sample();
    facts["items"][1]["amount"]["value"]["units"] = json!(230);
    facts["items"][1]["amount"]["source"]["quote"] = json!("2.30");
    let text = "Corner Shop\n28/02/2024\nTea 2.50\nCake 2.30\nVAT 0.80\nTotal 4.80";
    let (address, server) = fake(reply(facts), 1, text);
    let response = run(
        Request::Read { text: text.into() },
        &mut context(&dir, &address),
    )
    .unwrap();
    assert!(!response.unsure);
    server.join().unwrap();
}

#[test]
fn removes_only_old_temp_files_and_logs_removal() {
    let dir = tempfile::tempdir().unwrap();
    let mut ctx = TestCtx::new(dir.path());
    ctx.stop_after_emits = Some(0);
    for (name, age) in [
        (".old.tmp-a", 3_601),
        (".new.tmp-b", 0),
        ("receipt.txt", 7_200),
        (".tmp-c", 7_200),
    ] {
        fs::File::create(dir.path().join(name))
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(age))
            .unwrap();
    }
    assert!(matches!(read(&mut ctx), Err(Error::Stopped)));
    assert!(!dir.path().join(".old.tmp-a").exists());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 3);
    assert_eq!(ctx.logs.len(), 1);
    assert_eq!(ctx.logs[0].level, Level::Info);
}

#[test]
fn rejects_invalid_input_and_settings() {
    let dir = tempfile::tempdir().unwrap();
    let mut ctx = TestCtx::new(dir.path());
    assert!(matches!(
        run(Request::Read { text: " \n".into() }, &mut ctx),
        Err(Error::EmptyText)
    ));
    for address in ["localhost:11434", "192.0.2.1:11434", "127.0.0.1:0"] {
        ctx.settings.insert("model_address".into(), address.into());
        assert!(matches!(
            read(&mut ctx),
            Err(Error::Setting("model_address"))
        ));
    }
    ctx.settings.clear();
    for model in ["", "invalid name"] {
        ctx.settings.insert("model".into(), model.into());
        assert!(matches!(read(&mut ctx), Err(Error::Setting("model"))));
    }
}

#[test]
fn returns_a_model_error_for_an_invalid_or_incomplete_reply() {
    let dir = tempfile::tempdir().unwrap();
    for body in [
        "not JSON",
        r#"{"response":"{}","done":true}"#,
        r#"{"response":"{}","done":false}"#,
    ] {
        let (address, server) = fake(body.into(), 1, TEXT);
        assert!(matches!(
            read(&mut context(&dir, &address)),
            Err(Error::Model(_))
        ));
        server.join().unwrap();
    }
}

#[test]
fn returns_an_io_error_if_the_data_folder_cannot_be_read() {
    let dir = tempfile::tempdir().unwrap();
    let mut ctx = TestCtx::new(dir.path().join("crate"));
    fs::remove_dir(&ctx.data_dir).unwrap();
    assert!(matches!(read(&mut ctx), Err(Error::Io(_))));
}

#[test]
fn rejects_an_amount_that_does_not_match_its_quote() {
    let dir = tempfile::tempdir().unwrap();
    let mut facts = sample();
    facts["total"]["value"]["units"] = json!(481);
    let (address, server) = fake(reply(facts), 1, TEXT);
    let response = read(&mut context(&dir, &address)).unwrap();
    server.join().unwrap();
    assert!(response.unsure);
    assert!(response.total.is_none());
    assert_eq!(response.warnings, ["Invalid total on line 6"]);
}
