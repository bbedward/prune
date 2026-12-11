//! A provider written as any program: the track as JSON on stdin, the answer on stdout.
//! Ported from `command.go`.

use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::error::Error;
use crate::lrc::{MAX_SOURCE_BYTES, parse_lrc};
use crate::lyricsfile::parse_lyricsfile;
use crate::providers::Fetcher;
use crate::ttml::parse_ttml;
use crate::types::{Lyrics, Request};

const COMMAND_TIMEOUT: Duration = Duration::from_secs(8);
const WAIT_DELAY: Duration = Duration::from_secs(1);

#[derive(Serialize)]
struct CommandQuery<'a> {
    title: &'a str,
    artist: &'a str,
    #[serde(skip_serializing_if = "str::is_empty")]
    album: &'a str,
    #[serde(skip_serializing_if = "is_zero")]
    duration: i64,
}

fn is_zero(v: &i64) -> bool {
    *v == 0
}

#[derive(Deserialize, Default)]
struct CommandAnswer {
    #[serde(default)]
    format: Option<String>,
    #[serde(default)]
    lyrics: Option<String>,
    #[serde(default)]
    instrumental: Option<bool>,
}

/// A [`Fetcher`] that runs `name` per lookup, with the track as JSON on stdin and the answer on
/// stdout. The README has the format. After 8 seconds, or once the lookup has a winner (the
/// future is dropped), the command is killed along with everything it started.
pub fn command(name: impl Into<String>, args: impl IntoIterator<Item = impl Into<String>>) -> Fetcher {
    command_with_timeout(name, args, COMMAND_TIMEOUT)
}

pub(crate) fn command_with_timeout(
    name: impl Into<String>,
    args: impl IntoIterator<Item = impl Into<String>>,
    timeout: Duration,
) -> Fetcher {
    let name: Arc<str> = name.into().into();
    let args: Arc<[String]> = args.into_iter().map(Into::into).collect();
    Arc::new(move |req: Request| {
        let name = name.clone();
        let args = args.clone();
        Box::pin(async move { run(&name, &args, &req, timeout).await })
    })
}

/// Kills the command's whole process group unless it finished, including when the lookup drops
/// the future.
struct Group {
    pid: Option<i32>,
}

impl Group {
    fn kill(&mut self) {
        #[cfg(unix)]
        if let Some(pid) = self.pid.take() {
            // SAFETY: kill(2) on a negative pid signals the process group we created; it touches
            // no memory.
            unsafe {
                libc::kill(-pid, libc::SIGKILL);
            }
        }
        #[cfg(not(unix))]
        {
            self.pid = None;
        }
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        self.kill();
    }
}

async fn run(name: &str, args: &[String], req: &Request, timeout: Duration) -> Result<Lyrics, Error> {
    let query = serde_json::to_vec(&CommandQuery {
        title: &req.title,
        artist: &req.artist,
        album: &req.album,
        duration: req.seconds(),
    })
    .map_err(|e| Error::Command(e.to_string()))?;
    let started = Instant::now();
    let mut cmd = tokio::process::Command::new(name);
    cmd.args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);
    let mut child = cmd.spawn().map_err(|e| Error::Command(e.to_string()))?;
    let mut group = Group { pid: child.id().map(|pid| pid as i32) };

    let mut stdin = child.stdin.take();
    let mut stdout = child.stdout.take().ok_or_else(|| Error::Command("no stdout".into()))?;
    let work = async {
        if let Some(mut stdin) = stdin.take() {
            // A command that does not read its input is fine.
            let _ = stdin.write_all(&query).await;
            drop(stdin);
        }
        let mut data = Vec::new();
        let mut chunk = [0u8; 16 << 10];
        loop {
            let n = stdout.read(&mut chunk).await.map_err(Error::from)?;
            if n == 0 {
                break;
            }
            if data.len() + n > MAX_SOURCE_BYTES {
                return Err(Error::TooLarge);
            }
            data.extend_from_slice(&chunk[..n]);
        }
        Ok(data)
    };
    let output = match tokio::time::timeout(timeout, work).await {
        Err(_) => {
            group.kill();
            let _ = tokio::time::timeout(WAIT_DELAY, child.wait()).await;
            return Err(Error::Timeout(format!(
                "timed out after {}ms: context deadline exceeded",
                started.elapsed().as_millis()
            )));
        }
        Ok(Err(e)) => {
            group.kill();
            let _ = tokio::time::timeout(WAIT_DELAY, child.wait()).await;
            return Err(e);
        }
        Ok(Ok(data)) => data,
    };
    let remaining = timeout.saturating_sub(started.elapsed());
    let status = match tokio::time::timeout(remaining.max(Duration::from_millis(1)), child.wait()).await {
        Ok(status) => status.map_err(Error::from)?,
        Err(_) => {
            group.kill();
            return Err(Error::Timeout(format!(
                "timed out after {}ms: context deadline exceeded",
                started.elapsed().as_millis()
            )));
        }
    };
    // Exited: its group may hold children that outlived it, kill them as Go's cmd.Cancel would not;
    // a clean exit leaves nothing to signal.
    group.pid = None;
    if !status.success() {
        return Err(Error::Command(format!("{status}")));
    }
    decode_command(&output)
}

pub(crate) fn decode_command(output: &[u8]) -> Result<Lyrics, Error> {
    if output.trim_ascii().is_empty() {
        return Ok(Lyrics::default());
    }
    let answer: CommandAnswer = serde_json::from_slice(output).map_err(|e| Error::InvalidResponse(e.to_string()))?;
    if answer.instrumental.unwrap_or(false) {
        return Ok(Lyrics { instrumental: true, ..Default::default() });
    }
    let lyrics = answer.lyrics.unwrap_or_default();
    if lyrics.is_empty() {
        return Ok(Lyrics::default());
    }
    let format = answer.format.unwrap_or_default();
    match format.as_str() {
        "lrc" => parse_lrc(lyrics.as_bytes()),
        "ttml" => parse_ttml(lyrics.as_bytes()),
        "lyricsfile" => parse_lyricsfile(lyrics.as_bytes()),
        _ => Err(Error::UnknownFormat(format)),
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::client::Client;
    use crate::providers::{Options, Source};
    use crate::types::Provider;
    use std::os::unix::fs::PermissionsExt;

    #[tokio::test]
    async fn command_source() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("provider");
        let body = r#"#!/bin/sh
case "$(cat)" in
*'"title":"Hit"'*) printf '{"format":"lrc","lyrics":"[00:01.00]hello"}' ;;
*'"title":"Broken"'*) exit 1 ;;
*'"title":"Large"'*) head -c 600000 /dev/zero ;;
*'"title":"Hang"'*) sleep 30 & wait ;;
esac
"#;
        std::fs::write(&script, body).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let cache = tempfile::tempdir().unwrap();
        let path = script.to_string_lossy().into_owned();
        let fetch = command(path.clone(), Vec::<String>::new());
        let client = Client::new(Options {
            cache_dir: Some(cache.path().to_path_buf()),
            resolve: Some(Arc::new(move |provider: &Provider| {
                (provider == "plugin").then(|| Source {
                    attribution: Default::default(),
                    word_sync: false,
                    fetch: fetch.clone(),
                })
            })),
            ..Default::default()
        });
        let lookup = |title: &str| {
            let client = client.clone();
            let req = Request {
                artist: "Artist".into(),
                title: title.into(),
                providers: Some(vec![Provider::new("plugin")]),
                ..Default::default()
            };
            async move { client.lookup(&req).await }
        };

        let hit = lookup("Hit").await.unwrap();
        assert!(hit.source == "plugin" && hit.synced.len() == 1 && hit.synced[0].text == "hello", "hit = {hit:?}");
        let miss = lookup("Miss").await.unwrap();
        assert!(!miss.found, "empty output = {miss:?}");
        assert!(lookup("Broken").await.is_err(), "a failing command was reported as missing lyrics");
        assert_eq!(lookup("Large").await.unwrap_err(), Error::TooLarge);

        let started = Instant::now();
        let fetch = command_with_timeout(path, Vec::<String>::new(), Duration::from_millis(100));
        let err =
            fetch(Request { artist: "Artist".into(), title: "Hang".into(), ..Default::default() }).await.unwrap_err();
        assert!(
            err.is_timeout()
                && err.to_string().contains("timed out after")
                && started.elapsed() < Duration::from_secs(5),
            "hanging command = {err} after {:?}",
            started.elapsed()
        );
    }
}
