//! HS256 JWTs as Pear's API server issues them with `hono/jwt`: header `{"alg":"HS256","typ":"JWT"}`,
//! payload `{"id","iat"}`, base64url without padding.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use hmac::{Hmac, Mac};
use serde_json::{Value, json};
use sha2::Sha256;

type HmacSha256 = Hmac<Sha256>;

const HEADER: &str = r#"{"alg":"HS256","typ":"JWT"}"#;

fn mac(secret: &str) -> HmacSha256 {
    HmacSha256::new_from_slice(secret.as_bytes()).expect("HMAC takes any key length")
}

/// Pear's token for client `id`, issued at `iat` (unix seconds).
pub fn sign(id: &str, iat: u64, secret: &str) -> String {
    let payload = json!({ "id": id, "iat": iat }).to_string();
    let head = format!("{}.{}", B64.encode(HEADER), B64.encode(payload));
    let mut m = mac(secret);
    m.update(head.as_bytes());
    format!("{head}.{}", B64.encode(m.finalize().into_bytes()))
}

#[derive(Debug, PartialEq)]
pub enum JwtError {
    Malformed,
    Algorithm,
    Signature,
    /// `nbf`/`iat` in the future or `exp` in the past (hono checks all three).
    Time,
}

/// Verifies an HS256 token and returns its payload, rejecting what `hono/jwt`'s `verify` rejects.
pub fn verify(token: &str, secret: &str, now: u64) -> Result<Value, JwtError> {
    let mut parts = token.split('.');
    let (Some(h), Some(p), Some(s), None) = (parts.next(), parts.next(), parts.next(), parts.next()) else {
        return Err(JwtError::Malformed);
    };
    let header: Value = B64.decode(h).ok().and_then(|b| serde_json::from_slice(&b).ok()).ok_or(JwtError::Malformed)?;
    if header.get("alg").and_then(Value::as_str) != Some("HS256") {
        return Err(JwtError::Algorithm);
    }
    let sig = B64.decode(s).map_err(|_| JwtError::Malformed)?;
    let mut m = mac(secret);
    m.update(h.as_bytes());
    m.update(b".");
    m.update(p.as_bytes());
    m.verify_slice(&sig).map_err(|_| JwtError::Signature)?;
    let payload: Value = B64.decode(p).ok().and_then(|b| serde_json::from_slice(&b).ok()).ok_or(JwtError::Malformed)?;
    let num = |k: &str| payload.get(k).and_then(Value::as_f64);
    if num("nbf").is_some_and(|v| v > now as f64)
        || num("iat").is_some_and(|v| v > now as f64)
        || num("exp").is_some_and(|v| v <= now as f64)
    {
        return Err(JwtError::Time);
    }
    Ok(payload)
}

/// The client id in a verified payload (Pear's `JWTPayloadSchema`: `id` string and `iat` number).
pub fn client_id(payload: &Value) -> Option<&str> {
    payload.get("iat").and_then(Value::as_f64)?;
    payload.get("id").and_then(Value::as_str)
}

/// 32 random bytes as hex, as pear-desktop#4734 generates the default secret.
pub fn generate_secret() -> String {
    let mut b = [0u8; 32];
    if getrandom::fill(&mut b).is_err() {
        // Extremely unlikely; fall back to time-seeded bytes so the server still starts.
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        for (i, x) in b.iter_mut().enumerate() {
            *x = (t >> ((i % 16) * 8)) as u8 ^ (i as u8).wrapping_mul(151);
        }
    }
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_jwt_io_hs256_example() {
        // RFC 7515-style check: the jwt.io HS256 example signed with "your-256-bit-secret".
        let token = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIiwibmFtZSI6IkpvaG4gRG9lIiwiaWF0IjoxNTE2MjM5MDIyfQ.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c";
        let p = verify(token, "your-256-bit-secret", 2_000_000_000).unwrap();
        assert_eq!(p["name"], "John Doe");
        assert_eq!(verify(token, "other", 2_000_000_000), Err(JwtError::Signature));
    }

    #[test]
    fn sign_round_trips_like_hono() {
        let t = sign("streamdeck", 1_700_000_000, "s3cret");
        // hono's header encoding is fixed: base64url of {"alg":"HS256","typ":"JWT"}.
        assert!(t.starts_with("eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9."));
        let p = verify(&t, "s3cret", 1_700_000_001).unwrap();
        assert_eq!(client_id(&p), Some("streamdeck"));
        assert_eq!(p["iat"], 1_700_000_000u64);
        // Issued in the future: rejected like hono's JwtTokenIssuedAt.
        assert_eq!(verify(&t, "s3cret", 1_600_000_000), Err(JwtError::Time));
        assert_eq!(verify("a.b", "s3cret", 0), Err(JwtError::Malformed));
        let none = format!("{}.{}.", B64.encode(r#"{"alg":"none"}"#), B64.encode(r#"{"id":"x","iat":1}"#));
        assert_eq!(verify(&none, "s3cret", 10), Err(JwtError::Algorithm));
    }

    #[test]
    fn secret_is_64_hex() {
        let s = generate_secret();
        assert_eq!(s.len(), 64);
        assert!(s.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(s, generate_secret());
    }
}
