//! A small local web server.

#![allow(dead_code)]

use blendhub_core::{InstalledBuild, Library};
use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};

#[derive(Default)]
pub struct State {
    pub files: HashMap<String, Vec<u8>>,
    /// Cut the connection after this many bytes, as many times as given.
    pub cut: Option<(usize, u32)>,
    /// Wait between blocks.
    pub slow: bool,
    pub log: Vec<String>,
    /// Paths starting with the first need the second as token.
    pub token: Option<(String, String)>,
    /// Paths starting with this get a browser check, as Cloudflare sends it.
    pub blocked: Option<String>,
}

pub struct Server {
    pub url: String,
    pub state: Arc<Mutex<State>>,
}

impl Server {
    pub fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let state = Arc::new(Mutex::new(State::default()));
        let shared = state.clone();
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let s = shared.clone();
                thread::spawn(move || answer(stream, s));
            }
        });
        Self { url, state }
    }

    pub fn put(&self, path: &str, data: impl Into<Vec<u8>>) {
        self.state.lock().unwrap().files.insert(path.into(), data.into());
    }

    /// Answers everything under `prefix` with a browser check.
    pub fn block(&self, prefix: &str) {
        self.state.lock().unwrap().blocked = Some(prefix.into());
    }

    pub fn requests(&self, part: &str) -> Vec<String> {
        self.state.lock().unwrap().log.iter().filter(|l| l.contains(part)).cloned().collect()
    }
}

fn answer(mut stream: TcpStream, state: Arc<Mutex<State>>) -> Option<()> {
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let mut first = String::new();
    reader.read_line(&mut first).ok()?;
    let path = first.split_whitespace().nth(1)?.to_owned();
    let (mut from, mut auth) = (0, None);
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).ok()?;
        if line.trim().is_empty() {
            break;
        }
        if let Some(t) = line.strip_prefix("Authorization: Bearer ").or(line.strip_prefix("authorization: Bearer ")) {
            auth = Some(t.trim().to_owned());
        }
        if let Some(r) = line.to_lowercase().strip_prefix("range: bytes=") {
            from = r.trim().trim_end_matches('-').parse().ok()?;
        }
    }
    let (data, cut, slow) = {
        let mut s = state.lock().unwrap();
        let with = if auth.is_some() { " with token" } else { "" };
        s.log.push(format!("{path} from {from}{with}"));
        let refused = s.token.as_ref().is_some_and(|(p, t)| path.starts_with(p.as_str()) && auth.as_ref() != Some(t));
        let data = if refused { None } else { s.files.get(&path).cloned() };
        if s.blocked.as_ref().is_some_and(|p| path.starts_with(p.as_str())) {
            drop(s);
            let page =
                "<html><title>Just a moment...</title><script src=\"/cdn-cgi/challenge-platform/x\"></script></html>";
            return write!(
                stream,
                "HTTP/1.1 403 Forbidden\r\ncf-mitigated: challenge\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}",
                page.len()
            )
            .ok();
        }
        if refused {
            drop(s);
            return stream.write_all(b"HTTP/1.1 401 No\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").ok();
        }
        let cut = match &mut s.cut {
            Some((at, times)) if path.ends_with(".xz") && *times > 0 => {
                *times -= 1;
                Some(*at)
            }
            _ => None,
        };
        (data, cut, s.slow && path.ends_with(".xz"))
    };
    let Some(data) = data else {
        return stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").ok();
    };
    if from > 0 && from >= data.len() {
        return stream.write_all(b"HTTP/1.1 416 No\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").ok();
    }
    let body = &data[from..];
    let head = if from > 0 {
        format!("206 Partial Content\r\nContent-Range: bytes {from}-{}/{}", data.len() - 1, data.len())
    } else {
        "200 OK".into()
    };
    write!(stream, "HTTP/1.1 {head}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).ok()?;
    for block in body[..cut.unwrap_or(body.len()).min(body.len())].chunks(8192) {
        stream.write_all(block).ok()?;
        if slow {
            thread::sleep(Duration::from_millis(30));
        }
    }
    Some(())
}

/// Adds a script as a build. Another test starting a program at the same moment can keep the new
/// script's file open for an instant, so this tries again.
pub fn add(library: &Library, folder: &Path) -> InstalledBuild {
    for _ in 0..50 {
        if let Ok(b) = library.add_existing(folder) {
            return b;
        }
        thread::sleep(Duration::from_millis(20));
    }
    library.add_existing(folder).unwrap()
}
