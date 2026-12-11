//! A tiny HTTP/1.1 server for tests: serves one file, honouring googlevideo's `range=a-b` query
//! parameter (and refusing `Range:` headers with 403, like googlevideo does). Records requests.

#![allow(dead_code)]

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Clone, Debug)]
pub struct Request {
    pub path: String,
    pub range: Option<(u64, u64)>,
    pub had_range_header: bool,
}

pub struct Server {
    pub port: u16,
    pub requests: Arc<Mutex<Vec<Request>>>,
    /// Answer 403 from now on.
    pub forbid: Arc<AtomicBool>,
    /// Answer 403 to requests whose range starts at or after this byte.
    pub forbid_from: Arc<AtomicUsize>,
    /// Bytes per second (0 = unlimited).
    pub throttle: Arc<AtomicUsize>,
}

impl Server {
    pub fn start(data: Vec<u8>) -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let forbid = Arc::new(AtomicBool::new(false));
        let forbid_from = Arc::new(AtomicUsize::new(usize::MAX));
        let throttle = Arc::new(AtomicUsize::new(0));
        let data = Arc::new(data);
        let (r, f, ff, t) = (
            requests.clone(),
            forbid.clone(),
            forbid_from.clone(),
            throttle.clone(),
        );
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (data, r, f, ff, t) =
                    (data.clone(), r.clone(), f.clone(), ff.clone(), t.clone());
                std::thread::spawn(move || {
                    let _ = serve(stream, &data, &r, &f, &ff, &t);
                });
            }
        });
        Server {
            port,
            requests,
            forbid,
            forbid_from,
            throttle,
        }
    }

    pub fn url(&self, name: &str) -> String {
        format!("http://127.0.0.1:{}/{name}?id=test&itag=251", self.port)
    }

    pub fn requests(&self) -> Vec<Request> {
        self.requests.lock().unwrap().clone()
    }
}

fn serve(
    mut stream: TcpStream,
    data: &[u8],
    log: &Mutex<Vec<Request>>,
    forbid: &AtomicBool,
    forbid_from: &AtomicUsize,
    throttle: &AtomicUsize,
) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            return Ok(());
        }
        let path = line.split_whitespace().nth(1).unwrap_or("/").to_owned();
        let mut had_range_header = false;
        loop {
            let mut h = String::new();
            reader.read_line(&mut h)?;
            if h.trim().is_empty() {
                break;
            }
            if h.to_ascii_lowercase().starts_with("range:") {
                had_range_header = true;
            }
        }
        let range = path.split_once('?').and_then(|(_, q)| {
            q.split('&').find_map(|kv| {
                let v = kv.strip_prefix("range=")?;
                let (a, b) = v.split_once('-')?;
                Some((a.parse().ok()?, b.parse().ok()?))
            })
        });
        log.lock().unwrap().push(Request {
            path: path.clone(),
            range,
            had_range_header,
        });
        let blocked = forbid.load(Ordering::Relaxed)
            || had_range_header
            || range.is_some_and(|(a, _)| a as usize >= forbid_from.load(Ordering::Relaxed));
        if blocked {
            stream.write_all(b"HTTP/1.1 403 Forbidden\r\ncontent-length: 0\r\n\r\n")?;
            continue;
        }
        let (a, b) = range.unwrap_or((0, data.len() as u64 - 1));
        let a = (a as usize).min(data.len());
        let b = ((b + 1) as usize).min(data.len());
        let body = &data[a..b];
        write!(
            stream,
            "HTTP/1.1 200 OK\r\ncontent-type: audio/webm\r\ncontent-length: {}\r\n\r\n",
            body.len()
        )?;
        let rate = throttle.load(Ordering::Relaxed);
        if rate == 0 {
            stream.write_all(body)?;
        } else {
            for chunk in body.chunks(rate / 20) {
                stream.write_all(chunk)?;
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        }
    }
}
