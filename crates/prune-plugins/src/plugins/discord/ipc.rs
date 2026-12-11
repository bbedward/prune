//! A small Discord IPC client: the local socket (Unix) or named pipe (Windows) the Discord
//! desktop client listens on, framed as `op: u32 LE, len: u32 LE, JSON`.

use serde_json::{Value, json};
use std::io;
use std::path::PathBuf;
use std::pin::Pin;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadHalf, WriteHalf};
use tokio::sync::mpsc;

pub const OP_HANDSHAKE: u32 = 0;
pub const OP_FRAME: u32 = 1;
pub const OP_CLOSE: u32 = 2;
pub const OP_PING: u32 = 3;
pub const OP_PONG: u32 = 4;

/// Frames larger than this are treated as a broken stream.
const MAX_FRAME: usize = 64 * 1024;

pub fn encode_frame(op: u32, payload: &Value) -> Vec<u8> {
    let body = serde_json::to_vec(payload).unwrap_or_default();
    let mut out = Vec::with_capacity(8 + body.len());
    out.extend_from_slice(&op.to_le_bytes());
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&body);
    out
}

/// Splits one frame off the front of `buf`: `Ok(Some((op, json, consumed)))`, `Ok(None)` if more
/// bytes are needed.
pub fn decode_frame(buf: &[u8]) -> io::Result<Option<(u32, Value, usize)>> {
    if buf.len() < 8 {
        return Ok(None);
    }
    let op = u32::from_le_bytes(buf[0..4].try_into().unwrap());
    let len = u32::from_le_bytes(buf[4..8].try_into().unwrap()) as usize;
    if len > MAX_FRAME {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "discord ipc frame too large"));
    }
    if buf.len() < 8 + len {
        return Ok(None);
    }
    let v = if len == 0 {
        Value::Null
    } else {
        serde_json::from_slice(&buf[8..8 + len]).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?
    };
    Ok(Some((op, v, 8 + len)))
}

pub async fn read_frame<R: AsyncRead + Unpin>(r: &mut R) -> io::Result<(u32, Value)> {
    let mut hdr = [0u8; 8];
    r.read_exact(&mut hdr).await?;
    let op = u32::from_le_bytes(hdr[0..4].try_into().unwrap());
    let len = u32::from_le_bytes(hdr[4..8].try_into().unwrap()) as usize;
    if len > MAX_FRAME {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "discord ipc frame too large"));
    }
    let mut body = vec![0u8; len];
    r.read_exact(&mut body).await?;
    let v = if len == 0 {
        Value::Null
    } else {
        serde_json::from_slice(&body).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?
    };
    Ok((op, v))
}

pub async fn write_frame<W: AsyncWrite + Unpin>(w: &mut W, op: u32, payload: &Value) -> io::Result<()> {
    w.write_all(&encode_frame(op, payload)).await?;
    w.flush().await
}

pub trait Stream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Stream for T {}
type BoxStream = Pin<Box<dyn Stream>>;

/// Where the Discord client may be listening, in the order to try.
pub fn default_endpoints() -> Vec<PathBuf> {
    #[cfg(windows)]
    {
        (0..10).map(|i| PathBuf::from(format!(r"\\.\pipe\discord-ipc-{i}"))).collect()
    }
    #[cfg(not(windows))]
    {
        let mut bases: Vec<PathBuf> = Vec::new();
        for var in ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"] {
            if let Some(v) = std::env::var_os(var) {
                let p = PathBuf::from(v);
                if !bases.contains(&p) {
                    bases.push(p);
                }
            }
        }
        bases.push(PathBuf::from("/tmp"));
        endpoints_in(&bases)
    }
}

/// `discord-ipc-0..9` in each directory and in its Flatpak / Snap subdirectories.
#[cfg_attr(windows, allow(dead_code))]
pub fn endpoints_in(dirs: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for d in dirs {
        for sub in ["", "app/com.discordapp.Discord", "snap.discord"] {
            let dir = if sub.is_empty() { d.clone() } else { d.join(sub) };
            for i in 0..10 {
                out.push(dir.join(format!("discord-ipc-{i}")));
            }
        }
    }
    out
}

async fn open(path: &PathBuf) -> io::Result<BoxStream> {
    #[cfg(unix)]
    {
        let s = tokio::net::UnixStream::connect(path).await?;
        Ok(Box::pin(s))
    }
    #[cfg(windows)]
    {
        let s = tokio::net::windows::named_pipe::ClientOptions::new().open(path)?;
        Ok(Box::pin(s))
    }
}

/// A live, handshaken connection. Incoming frames are read on their own task (answering pings);
/// `closed` resolves once the stream ends.
pub struct Connection {
    writer: WriteHalf<BoxStream>,
    incoming: mpsc::UnboundedReceiver<(u32, Value)>,
    pub user: Option<String>,
    nonce: u64,
    reader: tokio::task::JoinHandle<()>,
}

impl Connection {
    /// Connects to the first endpoint that answers and completes the handshake.
    pub async fn connect(endpoints: &[PathBuf], client_id: &str) -> io::Result<Self> {
        let mut last = io::Error::new(io::ErrorKind::NotFound, "no Discord IPC socket found");
        for p in endpoints {
            #[cfg(unix)]
            if !p.exists() {
                continue;
            }
            match open(p).await {
                Ok(s) => match Self::handshake(s, client_id).await {
                    Ok(c) => return Ok(c),
                    Err(e) => last = e,
                },
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    async fn handshake(stream: BoxStream, client_id: &str) -> io::Result<Self> {
        let (mut rd, mut wr) = tokio::io::split(stream);
        write_frame(&mut wr, OP_HANDSHAKE, &json!({ "v": 1, "client_id": client_id })).await?;
        let (op, v) = tokio::time::timeout(std::time::Duration::from_secs(10), read_frame(&mut rd))
            .await
            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "Discord handshake timed out"))??;
        if op != OP_FRAME || v.get("evt").and_then(Value::as_str) != Some("READY") {
            let msg = v.get("message").and_then(Value::as_str).unwrap_or("handshake refused").to_owned();
            return Err(io::Error::new(io::ErrorKind::ConnectionRefused, msg));
        }
        let user = v.pointer("/data/user/username").and_then(Value::as_str).map(str::to_owned);
        let (tx, incoming) = mpsc::unbounded_channel();
        let reader = tokio::spawn(read_loop(rd, tx));
        Ok(Self { writer: wr, incoming, user, nonce: 0, reader })
    }

    async fn command(&mut self, cmd: &str, args: Value) -> io::Result<()> {
        self.nonce += 1;
        let nonce = format!("prune-{}-{}", std::process::id(), self.nonce);
        write_frame(&mut self.writer, OP_FRAME, &json!({ "cmd": cmd, "args": args, "nonce": nonce })).await
    }

    /// `SET_ACTIVITY` with `activity`, or clears it with `None`.
    pub async fn set_activity(&mut self, activity: Option<Value>) -> io::Result<()> {
        self.command("SET_ACTIVITY", json!({ "pid": std::process::id(), "activity": activity })).await
    }

    /// The next frame from Discord (pings are answered by the connection itself); `None` once
    /// the connection is gone.
    pub async fn next_frame(&mut self) -> Option<(u32, Value)> {
        loop {
            let (op, v) = self.incoming.recv().await?;
            match op {
                OP_PING => {
                    if write_frame(&mut self.writer, OP_PONG, &v).await.is_err() {
                        return None;
                    }
                }
                OP_CLOSE => return None,
                _ => return Some((op, v)),
            }
        }
    }

    /// Sends a close frame and drops the stream.
    pub async fn close(mut self) {
        let _ = write_frame(&mut self.writer, OP_CLOSE, &json!({})).await;
        let _ = self.writer.shutdown().await;
        self.reader.abort();
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.reader.abort();
    }
}

async fn read_loop(mut rd: ReadHalf<BoxStream>, tx: mpsc::UnboundedSender<(u32, Value)>) {
    while let Ok(f) = read_frame(&mut rd).await {
        if tx.send(f).is_err() {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_roundtrip() {
        let v = json!({ "v": 1, "client_id": "123" });
        let bytes = encode_frame(OP_HANDSHAKE, &v);
        assert_eq!(&bytes[0..4], &[0, 0, 0, 0]);
        let len = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
        assert_eq!(len, bytes.len() - 8);
        assert_eq!(decode_frame(&bytes[..5]).unwrap(), None);
        assert_eq!(decode_frame(&bytes[..bytes.len() - 1]).unwrap(), None);
        let (op, back, used) = decode_frame(&bytes).unwrap().unwrap();
        assert_eq!((op, back, used), (OP_HANDSHAKE, v, bytes.len()));
    }

    #[test]
    fn frame_le_header() {
        let bytes = encode_frame(OP_PONG, &json!({}));
        assert_eq!(bytes, [4, 0, 0, 0, 2, 0, 0, 0, b'{', b'}']);
        let mut big = vec![1, 0, 0, 0];
        big.extend_from_slice(&(10_000_000u32).to_le_bytes());
        assert!(decode_frame(&big).is_err());
    }

    #[tokio::test]
    async fn async_read_write() {
        let (mut a, mut b) = tokio::io::duplex(1024);
        write_frame(&mut a, OP_FRAME, &json!({ "cmd": "X" })).await.unwrap();
        let (op, v) = read_frame(&mut b).await.unwrap();
        assert_eq!(op, OP_FRAME);
        assert_eq!(v["cmd"], "X");
    }

    #[test]
    fn endpoints_cover_flatpak_and_snap() {
        let e = endpoints_in(&[PathBuf::from("/run/user/1000")]);
        assert_eq!(e.len(), 30);
        assert_eq!(e[0], PathBuf::from("/run/user/1000/discord-ipc-0"));
        assert!(e.contains(&PathBuf::from("/run/user/1000/app/com.discordapp.Discord/discord-ipc-3")));
        assert!(e.contains(&PathBuf::from("/run/user/1000/snap.discord/discord-ipc-9")));
    }
}
