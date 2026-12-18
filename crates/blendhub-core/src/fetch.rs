//! Reading from servers: small texts, and large files that can be stopped and continued.

use crate::{Error, Result};
use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{RecvTimeoutError, sync_channel},
    },
    thread,
    time::{Duration, Instant},
};
use ureq::Agent;

/// Stops a running operation from another thread.
#[derive(Debug, Clone, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }

    pub(crate) fn check(&self) -> Result<()> {
        if self.is_cancelled() { Err(Error::Cancelled) } else { Ok(()) }
    }
}

const TEXT_LIMIT: u64 = 16 * 1024 * 1024;
const TEXT_TIMEOUT: Duration = Duration::from_secs(30);
const STALL: Duration = Duration::from_secs(60);
const TRIES: u32 = 4;

pub(crate) fn agent() -> Agent {
    Agent::config_builder()
        .user_agent(concat!("Blendhub/", env!("CARGO_PKG_VERSION")))
        .timeout_connect(Some(Duration::from_secs(20)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .http_status_as_error(false)
        .build()
        .into()
}

fn network(e: ureq::Error) -> Error {
    Error::Network(e.to_string())
}

pub(crate) fn text(agent: &Agent, url: &str) -> Result<String> {
    text_with(agent, url, None)
}

/// Like `text`, with a token for repositories that need one.
pub(crate) fn text_with(agent: &Agent, url: &str, token: Option<&str>) -> Result<String> {
    let mut request = agent.get(url).header("Accept", "application/json");
    if let Some(t) = token {
        request = request.header("Authorization", format!("Bearer {t}"));
    }
    let mut r = request.config().timeout_global(Some(TEXT_TIMEOUT)).build().call().map_err(network)?;
    let status = r.status().as_u16();
    let body = r.body_mut().with_config().limit(TEXT_LIMIT).lossy_utf8(true).read_to_string();
    let challenge = |b: &str| ["Just a moment", "cf_chl_opt", "challenge-platform"].iter().any(|m| b.contains(m));
    if body.as_deref().is_ok_and(challenge) {
        return Err(Error::Blocked);
    }
    if !(200..300).contains(&status) {
        return Err(Error::Server(status));
    }
    body.map_err(network)
}

/// Downloads `url` to `path`. Bytes already there are kept and the rest is requested, so a stopped
/// download continues. Broken connections are retried.
pub(crate) fn file(
    agent: &Agent,
    token: Option<&str>,
    url: &str,
    path: &Path,
    cancel: &Cancel,
    progress: &dyn Fn(u64, Option<u64>),
) -> Result<()> {
    let mut failed = 0;
    loop {
        let before = path.metadata().map_or(0, |m| m.len());
        let error = match attempt(agent, token, url, path, before, cancel, progress) {
            Err(e @ (Error::Network(_) | Error::Server(500..))) => e,
            other => return other,
        };
        // A connection that moved the download forward does not count as a failure.
        failed = if path.metadata().map_or(0, |m| m.len()) > before { 1 } else { failed + 1 };
        if failed >= TRIES {
            return Err(error);
        }
        let wait = Instant::now();
        while wait.elapsed() < Duration::from_millis(500 << failed) {
            cancel.check()?;
            thread::sleep(Duration::from_millis(50));
        }
    }
}

pub(crate) fn sha256(path: &Path) -> Result<String> {
    let (mut file, mut hash, mut part) = (File::open(path)?, Sha256::new(), vec![0; 256 * 1024]);
    loop {
        match file.read(&mut part)? {
            0 => return Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect()),
            n => hash.update(&part[..n]),
        }
    }
}

fn attempt(
    agent: &Agent,
    token: Option<&str>,
    url: &str,
    path: &Path,
    have: u64,
    cancel: &Cancel,
    progress: &dyn Fn(u64, Option<u64>),
) -> Result<()> {
    cancel.check()?;
    let mut request = agent.get(url);
    if let Some(t) = token {
        request = request.header("Authorization", format!("Bearer {t}"));
    }
    if have > 0 {
        request = request.header("Range", format!("bytes={have}-"));
    }
    let response = request.call().map_err(network)?;
    let header = |n: &str| response.headers().get(n).and_then(|v| v.to_str().ok()).map(str::to_owned);
    let (mut done, total) = match response.status().as_u16() {
        206 => {
            let range = header("content-range").unwrap_or_default();
            if !range.starts_with(&format!("bytes {have}-")) {
                return Err(Error::Format(format!("content-range: {range}")));
            }
            (have, range.rsplit('/').next().and_then(|t| t.parse().ok()))
        }
        200 => (0, header("content-length").and_then(|l| l.parse().ok())),
        // Nothing is left to send: the file is either complete or wrong, which the checksum decides.
        416 if have > 0 => return Ok(()),
        status => return Err(Error::Server(status)),
    };
    let mut out = if done == 0 { File::create(path)? } else { OpenOptions::new().append(true).open(path)? };

    // Reading happens on its own thread, so that a silent connection cannot hold up a cancel.
    let (send, receive) = sync_channel::<std::io::Result<Vec<u8>>>(16);
    let mut body = response.into_body().into_reader();
    thread::spawn(move || {
        loop {
            let mut chunk = vec![0; 128 * 1024];
            let part = body.read(&mut chunk).map(|n| {
                chunk.truncate(n);
                chunk
            });
            let last = part.as_ref().map_or(true, Vec::is_empty);
            if send.send(part).is_err() || last {
                return;
            }
        }
    });

    progress(done, total);
    let (mut heard, mut shown) = (Instant::now(), Instant::now());
    loop {
        cancel.check()?;
        match receive.recv_timeout(Duration::from_millis(100)) {
            Ok(Ok(chunk)) if chunk.is_empty() => break,
            Ok(Ok(chunk)) => {
                out.write_all(&chunk)?;
                done += chunk.len() as u64;
                heard = Instant::now();
                if shown.elapsed() > Duration::from_millis(100) {
                    shown = Instant::now();
                    progress(done, total);
                }
            }
            Ok(Err(e)) => return Err(Error::Network(e.to_string())),
            Err(RecvTimeoutError::Timeout) if heard.elapsed() < STALL => {}
            Err(_) => return Err(Error::Network("connection went silent".into())),
        }
    }
    out.flush()?;
    progress(done, total);
    match total {
        Some(t) if done < t => Err(Error::Network(format!("connection ended at {done} of {t}"))),
        _ => Ok(()),
    }
}
