//! Picks the output: `rune_out` (Rune's AudioOutput) or `cpal_out` (cpal). iOS and Android always
//! use cpal, as Rune has no output there; elsewhere Rune wins when its feature is on.

fn main() {
    println!("cargo::rustc-check-cfg=cfg(rune_out, cpal_out)");
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let mobile = os == "ios" || os == "android";
    let rune = !mobile && std::env::var_os("CARGO_FEATURE_RUNE_OUTPUT").is_some();
    let cpal = !rune && (mobile || std::env::var_os("CARGO_FEATURE_CPAL_OUTPUT").is_some());
    if rune {
        println!("cargo::rustc-cfg=rune_out");
    }
    if cpal {
        println!("cargo::rustc-cfg=cpal_out");
    }
}
