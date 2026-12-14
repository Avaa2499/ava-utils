use super::{Error, Settings};
use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::{self, Read};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use ureq::Agent;
use ureq::config::Config;
use ureq::http::{HeaderValue, Uri};
use ureq::unversioned::resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::{DefaultConnector, NextTimeout};

const MAX_REPLY_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Clone, Copy, Deserialize, Serialize)]
pub(crate) enum Method {
    Get,
    Post,
    Patch,
    Delete,
}

pub(crate) struct Api {
    agent: Agent,
    base: String,
    key: HeaderValue,
}

#[derive(Debug)]
struct LoopbackHttp;

impl Resolver for LoopbackHttp {
    fn resolve(
        &self,
        uri: &Uri,
        config: &Config,
        timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let addresses = DefaultResolver::default().resolve(uri, config, timeout)?;
        if uri.scheme_str() != Some("http") {
            return Ok(addresses);
        }
        let mut loopback = self.empty();
        for address in addresses
            .iter()
            .filter(|addr| addr.ip().to_canonical().is_loopback())
        {
            loopback.push(*address);
        }
        if loopback.is_empty() {
            return Err(ureq::Error::HostNotFound);
        }
        Ok(loopback)
    }
}

impl Api {
    pub(crate) fn connect(settings: &Settings) -> Result<Self, Error> {
        let key = read_key(&settings.key_command, settings.timeout)?;
        let mut key = HeaderValue::from_str(&key)
            .map_err(|_| Error::Key("command printed an invalid HTTP header value".into()))?;
        key.set_sensitive(true);
        let config = Agent::config_builder()
            .timeout_global(Some(settings.timeout))
            .max_redirects(0)
            .http_status_as_error(false)
            .proxy(None)
            .build();
        let agent = Agent::with_parts(config, DefaultConnector::new(), LoopbackHttp);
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
        if !status.is_success() {
            return Err(Error::Status(status.as_u16()));
        }
        let mut bytes = Vec::new();
        reply
            .into_body()
            .into_reader()
            .take(MAX_REPLY_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| Error::InvalidReply("cannot read reply body"))?;
        if bytes.len() as u64 > MAX_REPLY_BYTES {
            return Err(Error::InvalidReply("reply too large"));
        }
        if bytes.iter().all(u8::is_ascii_whitespace) {
            return Ok(Value::Null);
        }
        let value = serde_json::from_slice(&bytes).map_err(|_| Error::InvalidReply("not JSON"))?;
        if contains_key(&value, self.key.as_bytes()) {
            return Err(Error::InvalidReply("reply contains the API key"));
        }
        Ok(value)
    }

    pub(crate) fn get(&self, path: &str) -> Result<Value, Error> {
        self.call(Method::Get, path, None)
    }
}

fn contains_key(value: &Value, key: &[u8]) -> bool {
    let contains = |text: &str| text.as_bytes().windows(key.len()).any(|part| part == key);
    match value {
        Value::String(text) => contains(text),
        Value::Array(items) => items.iter().any(|item| contains_key(item, key)),
        Value::Object(fields) => fields
            .iter()
            .any(|(name, value)| contains(name) || contains_key(value, key)),
        _ => false,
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

pub(crate) fn read_key(command: &str, timeout: Duration) -> Result<String, Error> {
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
    let mut stdout = child.stdout.take().expect("stdout is piped");
    let mut read = || -> Result<Vec<u8>, Error> {
        let output_error =
            |error: io::Error| Error::Key(format!("cannot read {program} output: {error}"));
        let flags = fcntl_getfl(&stdout).map_err(|error| output_error(error.into()))?;
        fcntl_setfl(&stdout, flags | OFlags::NONBLOCK)
            .map_err(|error| output_error(error.into()))?;
        let started = Instant::now();
        let mut out = Vec::new();
        let mut buffer = [0; 4096];
        let mut eof = false;
        loop {
            if started.elapsed() >= timeout {
                return Err(Error::Key(format!("{program} timed out")));
            }
            if !eof {
                match stdout.read(&mut buffer) {
                    Ok(0) => eof = true,
                    Ok(size) if out.len() + size > buffer.len() => {
                        return Err(Error::Key(format!("{program} printed too much output")));
                    }
                    Ok(size) => {
                        out.extend_from_slice(&buffer[..size]);
                        continue;
                    }
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                    Err(error) => return Err(output_error(error)),
                }
            }
            if let Some(status) = child
                .try_wait()
                .map_err(|error| Error::Key(format!("cannot wait for {program}: {error}")))?
            {
                if !status.success() {
                    return Err(Error::Key(format!("{program} failed ({status})")));
                }
                if eof {
                    return Ok(out);
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    let out = match read() {
        Ok(out) => out,
        Err(error) => {
            drop(stdout);
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
    };
    let key = String::from_utf8(out)
        .ok()
        .map(|text| text.trim().to_owned())
        .filter(|key| !key.is_empty() && !key.chars().any(char::is_control))
        .ok_or_else(|| Error::Key(format!("{program} printed no usable key")))?;
    Ok(key)
}
