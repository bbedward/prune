//! Cookie auth: parsing cookies (a `Cookie:` header or a Netscape `cookies.txt`), the SAPISIDHASH
//! `Authorization` header the web client sends, and the cookie file under the data dir.

use crate::error::{Error, Result};
use sha1::{Digest, Sha1};
use std::path::{Path, PathBuf};

pub const ORIGIN: &str = "https://music.youtube.com";

/// A signed-in browser session's cookies, in `Cookie:` header order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Cookies {
    pairs: Vec<(String, String)>,
}

impl Cookies {
    /// Parses either form: a Netscape `cookies.txt` (its fields are separated by tabs) or a
    /// `Cookie:` header.
    pub fn parse(text: &str) -> Result<Cookies> {
        match text.contains('\t') {
            true => Cookies::from_netscape(text),
            false => Cookies::from_header(text),
        }
    }

    /// Parses a `Cookie:` header value (`a=1; b=2`). A leading `Cookie:` is ignored.
    pub fn from_header(header: &str) -> Result<Cookies> {
        let header = header.trim();
        let header = header.strip_prefix("Cookie:").or_else(|| header.strip_prefix("cookie:")).unwrap_or(header);
        let mut c = Cookies::default();
        for part in header.split(';') {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            let (k, v) = part.split_once('=').ok_or_else(|| Error::Auth(format!("bad cookie pair {part:?}")))?;
            c.set(k.trim(), v.trim());
        }
        c.check()?;
        Ok(c)
    }

    /// Parses a Netscape HTTP cookie file (what browser "cookies.txt" exporters and yt-dlp write).
    /// Keeps cookies for youtube.com and its subdomains; `#HttpOnly_` lines count, other `#`
    /// lines are comments.
    pub fn from_netscape(text: &str) -> Result<Cookies> {
        let mut c = Cookies::default();
        for (n, line) in text.lines().enumerate() {
            let mut line = line.trim_end_matches(['\r', '\n']);
            if let Some(rest) = line.strip_prefix("#HttpOnly_") {
                line = rest;
            } else if line.trim().is_empty() || line.starts_with('#') {
                continue;
            }
            let fields: Vec<&str> = line.split('\t').collect();
            if fields.len() < 7 {
                return Err(Error::Auth(format!("cookies.txt line {}: expected 7 tab-separated fields", n + 1)));
            }
            let domain = fields[0].trim_start_matches('.');
            if domain != "youtube.com" && !domain.ends_with(".youtube.com") {
                continue;
            }
            c.set(fields[5], fields[6]);
        }
        c.check()?;
        Ok(c)
    }

    fn set(&mut self, k: &str, v: &str) {
        if let Some(p) = self.pairs.iter_mut().find(|(pk, _)| pk == k) {
            p.1 = v.to_owned();
        } else {
            self.pairs.push((k.to_owned(), v.to_owned()));
        }
    }

    fn check(&self) -> Result<()> {
        if self.sapisid().is_none() {
            return Err(Error::Auth("no SAPISID or __Secure-3PAPISID cookie: export cookies while signed in".into()));
        }
        Ok(())
    }

    pub fn get(&self, k: &str) -> Option<&str> {
        self.pairs.iter().find(|(pk, _)| pk == k).map(|(_, v)| v.as_str())
    }

    /// The `SAPISID` the hash is keyed on; browsers that only send the secure variant still work.
    pub fn sapisid(&self) -> Option<&str> {
        self.get("SAPISID").or_else(|| self.get("__Secure-3PAPISID"))
    }

    /// The `Cookie:` header value.
    pub fn header(&self) -> String {
        let mut s = String::new();
        for (i, (k, v)) in self.pairs.iter().enumerate() {
            if i > 0 {
                s.push_str("; ");
            }
            s.push_str(k);
            s.push('=');
            s.push_str(v);
        }
        s
    }

    /// The `Authorization` header for the given unix time: `SAPISIDHASH`, plus `SAPISID1PHASH` and
    /// `SAPISID3PHASH` when the `__Secure-1PAPISID` / `__Secure-3PAPISID` cookies are present,
    /// as the current web client sends it.
    pub fn authorization(&self, unix_time: u64, origin: &str) -> Option<String> {
        let mut parts = vec![sapisid_hash("SAPISIDHASH", self.sapisid()?, unix_time, origin)];
        if let Some(sid) = self.get("__Secure-1PAPISID") {
            parts.push(sapisid_hash("SAPISID1PHASH", sid, unix_time, origin));
        }
        if let Some(sid) = self.get("__Secure-3PAPISID") {
            parts.push(sapisid_hash("SAPISID3PHASH", sid, unix_time, origin));
        }
        Some(parts.join(" "))
    }
}

/// `<scheme> <ts>_<sha1(ts + " " + sid + " " + origin)>`.
pub fn sapisid_hash(scheme: &str, sid: &str, unix_time: u64, origin: &str) -> String {
    let digest = Sha1::digest(format!("{unix_time} {sid} {origin}").as_bytes());
    let mut hex = String::with_capacity(40);
    for b in digest {
        hex.push_str(&format!("{b:02x}"));
    }
    format!("{scheme} {unix_time}_{hex}")
}

pub fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Where the cookie header is kept: `<data_dir>/ytm-cookies.txt`, mode 0600.
#[derive(Clone, Debug)]
pub struct CookieStore {
    path: PathBuf,
}

impl CookieStore {
    pub fn new(data_dir: &Path) -> Self {
        Self { path: data_dir.join("ytm-cookies.txt") }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn load(&self) -> Option<Cookies> {
        let text = std::fs::read_to_string(&self.path).ok()?;
        Cookies::from_header(text.trim()).ok()
    }

    pub fn save(&self, c: &Cookies) -> Result<()> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = self.path.with_extension("txt.tmp");
        write_private(&tmp, c.header().as_bytes())?;
        std::fs::rename(&tmp, &self.path)?;
        Ok(())
    }

    pub fn clear(&self) -> Result<()> {
        match std::fs::remove_file(&self.path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }
}

/// Writes a file only its owner can read (mode 0600 on Unix).
#[cfg(unix)]
pub fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path)?;
    // An existing file keeps its old mode through `open`; tighten it.
    f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    f.write_all(bytes)
}

#[cfg(not(unix))]
pub fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    std::fs::write(path, bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sapisidhash_matches_reference() {
        // sha1("1700000000 abc/DEF https://music.youtube.com"), computed with Python's hashlib.
        let h = sapisid_hash("SAPISIDHASH", "abc/DEF", 1_700_000_000, ORIGIN);
        assert_eq!(h, "SAPISIDHASH 1700000000_e01d02cf367d3d97a8bb84d4164d4f89ec596c0a");
    }

    #[test]
    fn authorization_has_all_variants() {
        let c = Cookies::from_header("SAPISID=s0; __Secure-1PAPISID=s1; __Secure-3PAPISID=s3; SID=x").unwrap();
        let a = c.authorization(42, ORIGIN).unwrap();
        let parts: Vec<&str> = a.split(' ').collect();
        assert_eq!(parts.len(), 6);
        assert_eq!(parts[0], "SAPISIDHASH");
        assert_eq!(parts[2], "SAPISID1PHASH");
        assert_eq!(parts[4], "SAPISID3PHASH");
        assert_eq!(format!("{} {}", parts[0], parts[1]), sapisid_hash("SAPISIDHASH", "s0", 42, ORIGIN));
        assert_eq!(format!("{} {}", parts[2], parts[3]), sapisid_hash("SAPISID1PHASH", "s1", 42, ORIGIN));
        assert!(parts[1].starts_with("42_") && parts[1].len() == 3 + 40);
    }

    #[test]
    fn secure_only_cookie_still_signs() {
        let c = Cookies::from_header("__Secure-3PAPISID=s3").unwrap();
        assert_eq!(c.sapisid(), Some("s3"));
        let a = c.authorization(1, ORIGIN).unwrap();
        assert!(a.starts_with("SAPISIDHASH 1_") && a.contains(" SAPISID3PHASH 1_"));
    }

    #[test]
    fn header_parsing() {
        let c = Cookies::from_header("Cookie: SID=a=b; SAPISID=xyz ;  HSID=1;").unwrap();
        assert_eq!(c.get("SID"), Some("a=b"));
        assert_eq!(c.get("SAPISID"), Some("xyz"));
        assert_eq!(c.header(), "SID=a=b; SAPISID=xyz; HSID=1");
        assert!(Cookies::from_header("SID=a").is_err());
    }

    #[test]
    fn netscape_parsing() {
        let txt = include_str!("../tests/fixtures/cookies.txt");
        let c = Cookies::from_netscape(txt).unwrap();
        assert_eq!(c.get("SAPISID"), Some("sapi/sid"));
        assert_eq!(c.get("__Secure-3PSID"), Some("sec3"), "#HttpOnly_ lines are cookies");
        assert_eq!(c.get("LOGIN_INFO"), Some("login"), "music.youtube.com is kept");
        assert_eq!(c.get("NID"), None, "google.com cookies are dropped");
        assert_eq!(c.get("PREF"), Some("f6=40000000&tz=Europe.Paris"));
        assert!(Cookies::from_netscape("# Netscape HTTP Cookie File\n.youtube.com\tTRUE\n").is_err());
    }

    #[test]
    fn parse_takes_either_form() {
        let header = Cookies::parse("Cookie: SAPISID=sapi/sid; SID=x\n").unwrap();
        assert_eq!(header.header(), "SAPISID=sapi/sid; SID=x");
        let txt = Cookies::parse(include_str!("../tests/fixtures/cookies.txt")).unwrap();
        assert_eq!(txt.get("SAPISID"), Some("sapi/sid"));
    }

    #[test]
    fn store_roundtrip_is_private() {
        let dir = tempfile::tempdir().unwrap();
        let store = CookieStore::new(dir.path());
        assert!(store.load().is_none());
        let c = Cookies::from_header("SAPISID=abc; SID=def").unwrap();
        store.save(&c).unwrap();
        assert_eq!(store.load(), Some(c));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(store.path()).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        store.clear().unwrap();
        assert!(store.load().is_none());
        store.clear().unwrap();
    }
}
