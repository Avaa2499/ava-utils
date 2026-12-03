use super::{Error, Settings};
use serde_json::Value;
use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use ureq::Agent;

const MAX_REPLY_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Clone, Copy)]
pub(crate) enum Method {
    Get,
    Post,
    Patch,
    Delete,
}

pub(crate) struct Api {
    agent: Agent,
    base: String,
    key: String,
}

impl Api {
    pub(crate) fn connect(settings: &Settings) -> Result<Self, Error> {
        let key = read_key(&settings.key_command, settings.timeout)?;
        let agent: Agent = Agent::config_builder()
            .timeout_global(Some(settings.timeout))
            .max_redirects(0)
            .http_status_as_error(false)
            .proxy(None)
            .build()
            .into();
        Ok(Self {
            agent,
            base: settings.api_url.clone(),
            key,
        })
    }

    pub(crate) fn call(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Value, Error> {
        let url = format!("{}{path}", self.base);
        let reply = match method {
            Method::Get => self.agent.get(&url).header("X-API-Key", &self.key).call(),
            Method::Delete => self
                .agent
                .delete(&url)
                .header("X-API-Key", &self.key)
                .call(),
            Method::Post | Method::Patch => {
                let bytes = serde_json::to_vec(body.unwrap_or(&Value::Null))
                    .map_err(|_| Error::InvalidReply("request body"))?;
                let request = match method {
                    Method::Post => self.agent.post(&url),
                    _ => self.agent.patch(&url),
                };
                request
                    .header("X-API-Key", &self.key)
                    .header("Content-Type", "application/json")
                    .send(&bytes[..])
            }
        }
        .map_err(|error| Error::Http(Box::new(error)))?;
        let status = reply.status();
        let mut bytes = Vec::new();
        reply
            .into_body()
            .into_reader()
            .take(MAX_REPLY_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(Error::Io)?;
        if bytes.len() as u64 > MAX_REPLY_BYTES {
            return Err(Error::InvalidReply("reply too large"));
        }
        if !status.is_success() {
            let text = String::from_utf8_lossy(&bytes);
            let text: String = text.trim().chars().take(200).collect();
            return Err(Error::Status(status.as_u16(), text));
        }
        if bytes.iter().all(u8::is_ascii_whitespace) {
            return Ok(Value::Null);
        }
        serde_json::from_slice(&bytes).map_err(|_| Error::InvalidReply("not JSON"))
    }

    pub(crate) fn get(&self, path: &str) -> Result<Value, Error> {
        self.call(Method::Get, path, None)
    }
}

pub(crate) fn encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn read_key(command: &str, timeout: Duration) -> Result<String, Error> {
    let mut parts = command.split_whitespace();
    let program = parts.next().ok_or_else(|| Error::InvalidSetting {
        name: "api_key_command",
        value: command.into(),
    })?;
    let mut child = Command::new(program)
        .args(parts)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| Error::Key(format!("cannot run {program}: {error}")))?;
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(5));
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(Error::Key(format!("{program} timed out")));
            }
            Err(error) => return Err(Error::Key(format!("cannot wait for {program}: {error}"))),
        }
    };
    if !status.success() {
        return Err(Error::Key(format!("{program} failed ({status})")));
    }
    let mut out = Vec::new();
    if let Some(stdout) = child.stdout.take() {
        stdout
            .take(4096)
            .read_to_end(&mut out)
            .map_err(|error| Error::Key(format!("cannot read {program} output: {error}")))?;
    }
    let key = String::from_utf8(out)
        .ok()
        .map(|text| text.trim().to_owned())
        .filter(|key| !key.is_empty() && !key.chars().any(char::is_control))
        .ok_or_else(|| Error::Key(format!("{program} printed no usable key")))?;
    Ok(key)
}
