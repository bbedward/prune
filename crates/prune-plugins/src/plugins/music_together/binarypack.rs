//! BinaryPack, PeerJS's default data-channel serialization (`peerjs-js-binarypack` 2.x, MIT).
//!
//! It looks like MessagePack but is not quite it: short strings use `0xb0 | len` (MessagePack's
//! fixstr is `0xa0`, which BinaryPack uses for short *binary*), `0xd8`/`0xd9` are string16/32 and
//! `0xda`/`0xdb` binary16/32. `undefined` packs as nil. Numbers follow JavaScript: an integral
//! value packs as the smallest integer encoding, anything else as a double.
//!
//! PeerJS also splits packed messages above 16300 bytes into chunk objects
//! `{__peerData: <msg id>, n, total, data: <binary>}`, and closes with `{__peerData: {type: "close"}}`.

use serde_json::{Map, Number, Value};

/// A BinaryPack value. Maps keep their order (JavaScript objects do too).
#[derive(Clone, Debug, PartialEq)]
pub enum Pack {
    Nil,
    Bool(bool),
    Int(i64),
    UInt(u64),
    Float(f64),
    Str(String),
    Bin(Vec<u8>),
    Array(Vec<Pack>),
    Map(Vec<(Pack, Pack)>),
}

impl Pack {
    pub fn get(&self, key: &str) -> Option<&Pack> {
        match self {
            Pack::Map(m) => m.iter().find(|(k, _)| matches!(k, Pack::Str(s) if s == key)).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match *self {
            Pack::Int(i) => Some(i as f64),
            Pack::UInt(u) => Some(u as f64),
            Pack::Float(f) => Some(f),
            _ => None,
        }
    }

    /// JSON view of the value (binary becomes an array of bytes, as `JSON.stringify` of a
    /// `Uint8Array` would not, but nothing in Music Together carries binary).
    pub fn to_json(&self) -> Value {
        match self {
            Pack::Nil => Value::Null,
            Pack::Bool(b) => Value::Bool(*b),
            Pack::Int(i) => Value::from(*i),
            Pack::UInt(u) => Value::from(*u),
            Pack::Float(f) => Number::from_f64(*f).map(Value::Number).unwrap_or(Value::Null),
            Pack::Str(s) => Value::String(s.clone()),
            Pack::Bin(b) => Value::Array(b.iter().map(|&x| Value::from(x)).collect()),
            Pack::Array(a) => Value::Array(a.iter().map(Pack::to_json).collect()),
            Pack::Map(m) => {
                let mut out = Map::new();
                for (k, v) in m {
                    let key = match k {
                        Pack::Str(s) => s.clone(),
                        other => match other.to_json() {
                            Value::String(s) => s,
                            v => v.to_string(),
                        },
                    };
                    out.insert(key, v.to_json());
                }
                Value::Object(out)
            }
        }
    }

    /// The value JavaScript would pack for this JSON (integral numbers become integers).
    pub fn from_json(v: &Value) -> Pack {
        match v {
            Value::Null => Pack::Nil,
            Value::Bool(b) => Pack::Bool(*b),
            Value::Number(n) => {
                if let Some(i) = n.as_i64() {
                    Pack::Int(i)
                } else if let Some(u) = n.as_u64() {
                    Pack::UInt(u)
                } else {
                    let f = n.as_f64().unwrap_or(0.0);
                    if f.fract() == 0.0 && f.abs() < 9.0e18 { Pack::Int(f as i64) } else { Pack::Float(f) }
                }
            }
            Value::String(s) => Pack::Str(s.clone()),
            Value::Array(a) => Pack::Array(a.iter().map(Pack::from_json).collect()),
            Value::Object(m) => Pack::Map(m.iter().map(|(k, v)| (Pack::Str(k.clone()), Pack::from_json(v))).collect()),
        }
    }
}

pub fn pack(v: &Pack) -> Vec<u8> {
    let mut out = Vec::new();
    write(&mut out, v);
    out
}

fn write_len(out: &mut Vec<u8>, len: usize, fix: u8, op16: u8, op32: u8) {
    if len <= 0x0f {
        out.push(fix + len as u8);
    } else if len <= 0xffff {
        out.push(op16);
        out.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        out.push(op32);
        out.extend_from_slice(&(len as u32).to_be_bytes());
    }
}

fn write_int(out: &mut Vec<u8>, n: i64) {
    if (-0x20..=0x7f).contains(&n) {
        out.push(n as u8);
    } else if (0..=0xff).contains(&n) {
        out.push(0xcc);
        out.push(n as u8);
    } else if (-0x80..=0x7f).contains(&n) {
        out.push(0xd0);
        out.push(n as i8 as u8);
    } else if (0..=0xffff).contains(&n) {
        out.push(0xcd);
        out.extend_from_slice(&(n as u16).to_be_bytes());
    } else if (-0x8000..=0x7fff).contains(&n) {
        out.push(0xd1);
        out.extend_from_slice(&(n as i16).to_be_bytes());
    } else if (0..=0xffff_ffff).contains(&n) {
        out.push(0xce);
        out.extend_from_slice(&(n as u32).to_be_bytes());
    } else if (-0x8000_0000..=0x7fff_ffff).contains(&n) {
        out.push(0xd2);
        out.extend_from_slice(&(n as i32).to_be_bytes());
    } else {
        out.push(0xd3);
        out.extend_from_slice(&n.to_be_bytes());
    }
}

fn write(out: &mut Vec<u8>, v: &Pack) {
    match v {
        Pack::Nil => out.push(0xc0),
        Pack::Bool(true) => out.push(0xc3),
        Pack::Bool(false) => out.push(0xc2),
        Pack::Int(i) => write_int(out, *i),
        Pack::UInt(u) => {
            if *u <= i64::MAX as u64 {
                write_int(out, *u as i64)
            } else {
                out.push(0xcf);
                out.extend_from_slice(&u.to_be_bytes());
            }
        }
        Pack::Float(f) => {
            if f.fract() == 0.0 && f.is_finite() && f.abs() < 9.0e18 {
                write_int(out, *f as i64);
            } else {
                out.push(0xcb);
                out.extend_from_slice(&f.to_bits().to_be_bytes());
            }
        }
        Pack::Str(s) => {
            write_len(out, s.len(), 0xb0, 0xd8, 0xd9);
            out.extend_from_slice(s.as_bytes());
        }
        Pack::Bin(b) => {
            write_len(out, b.len(), 0xa0, 0xda, 0xdb);
            out.extend_from_slice(b);
        }
        Pack::Array(a) => {
            write_len(out, a.len(), 0x90, 0xdc, 0xdd);
            for x in a {
                write(out, x);
            }
        }
        Pack::Map(m) => {
            write_len(out, m.len(), 0x80, 0xde, 0xdf);
            for (k, x) in m {
                write(out, k);
                write(out, x);
            }
        }
    }
}

#[derive(Debug, PartialEq)]
pub struct UnpackError;

impl std::fmt::Display for UnpackError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("BinaryPack: truncated or malformed data")
    }
}

pub fn unpack(data: &[u8]) -> Result<Pack, UnpackError> {
    let mut r = Reader { data, pos: 0 };
    r.value(0)
}

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl Reader<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8], UnpackError> {
        let end = self.pos.checked_add(n).ok_or(UnpackError)?;
        let s = self.data.get(self.pos..end).ok_or(UnpackError)?;
        self.pos = end;
        Ok(s)
    }
    fn u8(&mut self) -> Result<u8, UnpackError> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<usize, UnpackError> {
        let b = self.take(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]) as usize)
    }
    fn u32(&mut self) -> Result<usize, UnpackError> {
        let b = self.take(4)?;
        Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize)
    }
    fn u64(&mut self) -> Result<u64, UnpackError> {
        let b = self.take(8)?;
        Ok(u64::from_be_bytes(b.try_into().map_err(|_| UnpackError)?))
    }
    fn str(&mut self, n: usize) -> Result<Pack, UnpackError> {
        Ok(Pack::Str(String::from_utf8_lossy(self.take(n)?).into_owned()))
    }
    fn bin(&mut self, n: usize) -> Result<Pack, UnpackError> {
        Ok(Pack::Bin(self.take(n)?.to_vec()))
    }
    fn array(&mut self, n: usize, depth: usize) -> Result<Pack, UnpackError> {
        let mut a = Vec::with_capacity(n.min(1024));
        for _ in 0..n {
            a.push(self.value(depth + 1)?);
        }
        Ok(Pack::Array(a))
    }
    fn map(&mut self, n: usize, depth: usize) -> Result<Pack, UnpackError> {
        let mut m = Vec::with_capacity(n.min(1024));
        for _ in 0..n {
            let k = self.value(depth + 1)?;
            let v = self.value(depth + 1)?;
            m.push((k, v));
        }
        Ok(Pack::Map(m))
    }

    fn value(&mut self, depth: usize) -> Result<Pack, UnpackError> {
        if depth > 256 {
            return Err(UnpackError);
        }
        let t = self.u8()?;
        if t < 0x80 {
            return Ok(Pack::Int(t as i64));
        }
        if t >= 0xe0 {
            return Ok(Pack::Int(t as i8 as i64));
        }
        match t & 0xf0 {
            0xa0 => return self.bin((t & 0x0f) as usize),
            0xb0 => return self.str((t & 0x0f) as usize),
            0x90 => return self.array((t & 0x0f) as usize, depth),
            0x80 => return self.map((t & 0x0f) as usize, depth),
            _ => {}
        }
        Ok(match t {
            0xc0 | 0xc1 | 0xd4..=0xd7 => Pack::Nil,
            0xc2 => Pack::Bool(false),
            0xc3 => Pack::Bool(true),
            0xca => {
                let b = self.take(4)?;
                Pack::Float(f32::from_be_bytes([b[0], b[1], b[2], b[3]]) as f64)
            }
            0xcb => Pack::Float(f64::from_bits(self.u64()?)),
            0xcc => Pack::Int(self.u8()? as i64),
            0xcd => Pack::Int(self.u16()? as i64),
            0xce => Pack::Int(self.u32()? as i64),
            0xcf => Pack::UInt(self.u64()?),
            0xd0 => Pack::Int(self.u8()? as i8 as i64),
            0xd1 => Pack::Int(self.u16()? as u16 as i16 as i64),
            0xd2 => Pack::Int(self.u32()? as u32 as i32 as i64),
            0xd3 => Pack::Int(self.u64()? as i64),
            0xd8 => {
                let n = self.u16()?;
                self.str(n)?
            }
            0xd9 => {
                let n = self.u32()?;
                self.str(n)?
            }
            0xda => {
                let n = self.u16()?;
                self.bin(n)?
            }
            0xdb => {
                let n = self.u32()?;
                self.bin(n)?
            }
            0xdc => {
                let n = self.u16()?;
                self.array(n, depth)?
            }
            0xdd => {
                let n = self.u32()?;
                self.array(n, depth)?
            }
            0xde => {
                let n = self.u16()?;
                self.map(n, depth)?
            }
            0xdf => {
                let n = self.u32()?;
                self.map(n, depth)?
            }
            _ => return Err(UnpackError),
        })
    }
}

/// PeerJS `BinaryPackChunker.chunkedMTU`.
pub const CHUNK_MTU: usize = 16300;

/// Splits a packed message into PeerJS chunk messages (each packed), as `BinaryPack._sendChunks`.
pub fn chunk(packed: &[u8], msg_id: u32) -> Vec<Vec<u8>> {
    let total = packed.len().div_ceil(CHUNK_MTU);
    packed
        .chunks(CHUNK_MTU)
        .enumerate()
        .map(|(n, part)| {
            pack(&Pack::Map(vec![
                (Pack::Str("__peerData".into()), Pack::Int(msg_id as i64)),
                (Pack::Str("n".into()), Pack::Int(n as i64)),
                (Pack::Str("data".into()), Pack::Bin(part.to_vec())),
                (Pack::Str("total".into()), Pack::Int(total as i64)),
            ]))
        })
        .collect()
}

/// What one incoming data-channel message turned out to be.
#[derive(Debug, PartialEq)]
pub enum Incoming {
    Data(Pack),
    Close,
    /// A chunk was stored; the message isn't complete yet.
    Pending,
}

/// Reassembles chunked messages, as `BinaryPack._handleChunk`.
#[derive(Default)]
pub struct Dechunker {
    parts: std::collections::HashMap<i64, (Vec<Option<Vec<u8>>>, usize)>,
}

impl Dechunker {
    pub fn handle(&mut self, raw: &[u8]) -> Result<Incoming, UnpackError> {
        let v = unpack(raw)?;
        let Some(peer_data) = v.get("__peerData") else { return Ok(Incoming::Data(v)) };
        match peer_data {
            Pack::Nil | Pack::Bool(false) | Pack::Int(0) => Ok(Incoming::Data(v)),
            Pack::Map(_) => Ok(if matches!(peer_data.get("type"), Some(Pack::Str(t)) if t == "close") {
                Incoming::Close
            } else {
                Incoming::Pending
            }),
            id => {
                let id = id.as_f64().ok_or(UnpackError)? as i64;
                let n = v.get("n").and_then(Pack::as_f64).ok_or(UnpackError)? as usize;
                let total = v.get("total").and_then(Pack::as_f64).ok_or(UnpackError)? as usize;
                let Some(Pack::Bin(data)) = v.get("data") else { return Err(UnpackError) };
                if total == 0 || total > 1 << 16 || n >= total {
                    return Err(UnpackError);
                }
                let entry = self.parts.entry(id).or_insert_with(|| (vec![None; total], 0));
                if entry.0.len() != total {
                    return Err(UnpackError);
                }
                if entry.0[n].is_none() {
                    entry.1 += 1;
                }
                entry.0[n] = Some(data.clone());
                if entry.1 < total {
                    return Ok(Incoming::Pending);
                }
                let (parts, _) = self.parts.remove(&id).unwrap_or_default();
                let whole: Vec<u8> = parts.into_iter().flatten().flatten().collect();
                self.handle(&whole)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn known_encodings_match_peerjs_binarypack() {
        // Bytes as peerjs-js-binarypack 2.1.0 produces them.
        assert_eq!(pack(&Pack::from_json(&json!("ab"))), vec![0xb2, b'a', b'b']);
        assert_eq!(pack(&Pack::from_json(&json!(5))), vec![0x05]);
        assert_eq!(pack(&Pack::from_json(&json!(-3))), vec![0xfd]);
        assert_eq!(pack(&Pack::from_json(&json!(200))), vec![0xcc, 200]);
        assert_eq!(pack(&Pack::from_json(&json!(-100))), vec![0xd0, 0x9c]);
        assert_eq!(pack(&Pack::from_json(&json!(1000))), vec![0xcd, 0x03, 0xe8]);
        assert_eq!(pack(&Pack::from_json(&json!(70000))), vec![0xce, 0x00, 0x01, 0x11, 0x70]);
        assert_eq!(pack(&Pack::from_json(&json!(3.0))), vec![0x03]); // integral → integer
        assert_eq!(pack(&Pack::from_json(&json!(1.5))), vec![0xcb, 0x3f, 0xf8, 0, 0, 0, 0, 0, 0]);
        assert_eq!(pack(&Pack::from_json(&json!(null))), vec![0xc0]);
        assert_eq!(pack(&Pack::from_json(&json!(true))), vec![0xc3]);
        assert_eq!(pack(&Pack::from_json(&json!([1, "x"]))), vec![0x92, 0x01, 0xb1, b'x']);
        assert_eq!(pack(&Pack::from_json(&json!({"a": 1}))), vec![0x81, 0xb1, b'a', 0x01]);
        let long = "x".repeat(20);
        let p = pack(&Pack::Str(long.clone()));
        assert_eq!(&p[..3], &[0xd8, 0x00, 20]);
        assert_eq!(pack(&Pack::Bin(vec![1, 2])), vec![0xa2, 1, 2]);
    }

    #[test]
    fn roundtrips_pear_message() {
        let msg = json!({
            "type": "SYNC_PROGRESS",
            "payload": {"progress": 83.25, "state": 1, "index": 4},
            "after": null,
        });
        let packed = pack(&Pack::from_json(&msg));
        assert_eq!(unpack(&packed).unwrap().to_json(), msg);
        // Unicode survives.
        let s = json!({"name": "Gäst 🎵 曲"});
        assert_eq!(unpack(&pack(&Pack::from_json(&s))).unwrap().to_json(), s);
    }

    #[test]
    fn decodes_js_undefined_and_float32() {
        assert_eq!(unpack(&[0xc1]).unwrap(), Pack::Nil);
        assert_eq!(unpack(&[0xca, 0x3f, 0xc0, 0, 0]).unwrap(), Pack::Float(1.5));
        assert!(unpack(&[0xd8, 0x00]).is_err());
        assert!(unpack(&[0xb5, b'a']).is_err());
    }

    #[test]
    fn chunks_and_reassembles_like_peerjs() {
        let big = json!({"type": "SYNC_QUEUE", "payload": {"videoList": (0..900).map(|i| json!({"videoId": format!("vid{i:08}"), "ownerId": "8f1c2a3e-0000-4000-8000-000000000000"})).collect::<Vec<_>>()}, "after": null});
        let packed = pack(&Pack::from_json(&big));
        assert!(packed.len() > CHUNK_MTU);
        let chunks = chunk(&packed, 7);
        assert_eq!(chunks.len(), packed.len().div_ceil(CHUNK_MTU));
        let mut d = Dechunker::default();
        // Out of order delivery still reassembles.
        let mut out = None;
        for c in chunks.iter().rev() {
            match d.handle(c).unwrap() {
                Incoming::Pending => {}
                Incoming::Data(v) => out = Some(v),
                Incoming::Close => panic!(),
            }
        }
        assert_eq!(out.unwrap().to_json(), big);
        assert_eq!(
            d.handle(&pack(&Pack::from_json(&json!({"__peerData": {"type": "close"}})))).unwrap(),
            Incoming::Close
        );
    }
}
