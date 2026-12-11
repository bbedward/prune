//! Better Lyrics: TTML with word timing, voices and backing vocals. Ported from `betterlyrics.go`.

use std::time::Duration;

use serde::Deserialize;

use crate::error::Error;
use crate::providers::{Http, nullable};
use crate::ttml::parse_ttml;
use crate::types::{Lyrics, Request};

#[derive(Deserialize, Default)]
struct Payload {
    #[serde(default, deserialize_with = "nullable")]
    ttml: String,
}

pub(crate) async fn fetch(http: &Http, req: &Request) -> Result<Lyrics, Error> {
    let query = req.query("s", "a", "al", "d");
    let payload: Payload =
        http.get_json("https://lyrics-api.boidu.dev/getLyrics", &query, Duration::from_secs(4)).await?;
    if payload.ttml.is_empty() {
        return Err(Error::NotFound);
    }
    parse_ttml(payload.ttml.as_bytes())
}
