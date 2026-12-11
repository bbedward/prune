//! Look up lyrics from the command line, like dux-go's lyrics example.
//!
//! ```sh
//! cargo run -p prune-lyrics --example lyrics_fetch -- "Daft Punk" "Get Lucky" \
//!     [--album A] [--duration SECS] [--video-id ID] [--providers a,b] [--cache DIR] [--json]
//! ```

use std::time::Duration;

use prune_lyrics::{Client, Line, Options, Provider, Request, Voice};

fn usage() -> ! {
    eprintln!(
        "usage: lyrics_fetch <artist> <title> [--album A] [--duration SECS] [--video-id ID] [--providers a,b] [--cache DIR] [--json]"
    );
    std::process::exit(2);
}

#[tokio::main]
async fn main() {
    let mut args = std::env::args().skip(1);
    let mut positional = Vec::new();
    let mut req = Request::default();
    let mut json = false;
    let mut cache_dir = None;
    while let Some(arg) = args.next() {
        let mut value = || args.next().unwrap_or_else(|| usage());
        match arg.as_str() {
            "--album" => req.album = value(),
            "--duration" => req.duration = Duration::from_secs_f64(value().parse().unwrap_or_else(|_| usage())),
            "--video-id" => req.video_id = value(),
            "--providers" => {
                req.providers = Some(value().split(',').filter(|s| !s.is_empty()).map(Provider::new).collect())
            }
            "--cache" => cache_dir = Some(value().into()),
            "--json" => json = true,
            "-h" | "--help" => usage(),
            _ => positional.push(arg),
        }
    }
    let [artist, title] = <[String; 2]>::try_from(positional).unwrap_or_else(|_| usage());
    req.artist = artist;
    req.title = title;

    let client = Client::new(Options {
        cache_dir,
        user_agent: "prune-lyrics-example (+https://github.com/bbedward/prune)".into(),
        ..Default::default()
    });
    let result = match tokio::time::timeout(Duration::from_secs(15), client.lookup(&req)).await {
        Ok(Ok(result)) => result,
        Ok(Err(e)) => {
            eprintln!("lookup failed: {e}");
            std::process::exit(1);
        }
        Err(_) => {
            eprintln!("lookup failed: timed out");
            std::process::exit(1);
        }
    };
    if json {
        println!("{}", serde_json::to_string_pretty(&result).expect("serializable"));
        return;
    }
    if !result.found {
        println!("no lyrics");
        return;
    }
    println!(
        "source={} cached={} lines={} voices={}\n",
        result.source,
        result.cached,
        result.synced.len(),
        result.voices.len()
    );
    if result.instrumental {
        println!("(instrumental)");
        return;
    }
    if result.synced.is_empty() {
        println!("{}", result.plain);
        return;
    }
    for line in &result.synced {
        println!("{}", format(line, &result.voices));
    }
}

fn format(line: &Line, voices: &std::collections::BTreeMap<String, Voice>) -> String {
    let stamp = format!("{:.2}s", (line.start * 100.0).trunc() / 100.0);
    let mut text = line.text.clone();
    if line.background {
        text = format!("({text})");
    }
    if let Some(voice) = voices.get(&line.voice).filter(|v| !v.name.is_empty()) {
        text = format!("{}: {text}", voice.name);
    }
    if !line.words.is_empty() {
        text += &format!("  [{} words]", line.words.len());
    }
    format!("{stamp:>10}  {text}")
}
