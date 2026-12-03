use au_core::{Ctx, Level};
use std::io::Read;
use std::time::{Duration, Instant};

use crate::{Error, Response};

const SPEED_URL: &str = "https://speed.cloudflare.com/__down?bytes=10000000";

pub(super) fn run(ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    let url = ctx
        .setting("speed_url")
        .unwrap_or_else(|| SPEED_URL.into())
        .parse::<ureq::http::Uri>()
        .ok()
        .filter(|uri| matches!(uri.scheme_str(), Some("http" | "https")) && uri.host().is_some())
        .ok_or(Error::Setting("speed_url"))?;
    if ctx.stopping() {
        return Ok(Response::Stopped);
    }

    ctx.log(Level::Info, "Started download speed test");
    measure(url, ctx)
}

fn measure(url: ureq::http::Uri, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    let transfer_error = |error: &dyn std::error::Error| Error::Transfer(error.to_string());
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(30)))
        .timeout_recv_body(Some(Duration::from_secs(5)))
        .proxy(None)
        .max_redirects(0)
        .build()
        .into();
    let start = Instant::now();
    let mut response = agent
        .get(url)
        .header("Cache-Control", "no-cache")
        .call()
        .map_err(|error| transfer_error(&error))?;
    if !response.status().is_success() {
        return Err(Error::Transfer(format!("HTTP {}", response.status())));
    }
    let mut reader = response.body_mut().as_reader();
    let mut buffer = [0; 64 * 1024];
    let mut bytes = 0_u64;
    while !ctx.stopping() {
        let count = reader
            .read(&mut buffer)
            .map_err(|error| transfer_error(&error))?;
        if count == 0 {
            if bytes == 0 {
                return Err(Error::Transfer("No test data received".into()));
            }
            let elapsed = start.elapsed();
            let elapsed_ms = u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX);
            let rate = u128::from(bytes) * 8_000_000_000 / elapsed.as_nanos().max(1);
            return Ok(Response::Speed {
                bytes,
                elapsed_ms,
                bits_per_second: u64::try_from(rate).unwrap_or(u64::MAX),
            });
        }
        bytes = bytes.saturating_add(count as u64);
        ctx.progress();
    }
    Ok(Response::Stopped)
}
