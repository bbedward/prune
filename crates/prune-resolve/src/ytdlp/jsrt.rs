//! Finding a JS runtime for yt-dlp's challenge solver.

use crate::stream::JsRuntime;
use std::path::{Path, PathBuf};

/// yt-dlp's runtime names and their executables, in the order we prefer them.
pub const RUNTIMES: &[(&str, &str)] = &[("deno", "deno"), ("bun", "bun"), ("node", "node"), ("quickjs", "qjs")];

/// Resolves the configured runtime (see [`ResolverConfig::js_runtime`](crate::ResolverConfig)).
pub fn detect(override_: Option<&str>, bin_dir: &Path) -> Option<JsRuntime> {
    let dirs = search_dirs(bin_dir);
    match override_.map(str::trim).filter(|s| !s.is_empty()) {
        None => RUNTIMES
            .iter()
            .find_map(|(name, exe)| find_exe(exe, &dirs).map(|path| JsRuntime { name: (*name).into(), path })),
        Some(s) if s.eq_ignore_ascii_case("none") => None,
        Some(s) => parse_override(s, &dirs),
    }
}

fn parse_override(s: &str, dirs: &[PathBuf]) -> Option<JsRuntime> {
    // `name:path` (but not a Windows drive letter like `C:\…`).
    if let Some((name, path)) = s.split_once(':')
        && let Some((n, _)) = RUNTIMES.iter().find(|(n, _)| *n == name)
    {
        return Some(JsRuntime { name: (*n).into(), path: PathBuf::from(path) });
    }
    if let Some((name, exe)) = RUNTIMES.iter().find(|(n, e)| *n == s || *e == s) {
        return find_exe(exe, dirs).map(|path| JsRuntime { name: (*name).into(), path });
    }
    // A path: name it after the executable.
    let path = PathBuf::from(s);
    let stem = path.file_stem()?.to_str()?.to_ascii_lowercase();
    let (name, _) = RUNTIMES.iter().find(|(n, e)| stem == *n || stem == *e || stem.starts_with(n))?;
    path.is_file().then(|| JsRuntime { name: (*name).into(), path })
}

fn search_dirs(bin_dir: &Path) -> Vec<PathBuf> {
    let mut dirs = vec![bin_dir.to_path_buf()];
    if let Some(path) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&path));
    }
    // Apps started from Finder or a desktop launcher get a minimal PATH.
    #[cfg(unix)]
    {
        dirs.extend(["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/snap/bin"].map(PathBuf::from));
        if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
            for d in [".deno/bin", ".bun/bin", ".local/bin", ".volta/bin", ".cargo/bin"] {
                dirs.push(home.join(d));
            }
        }
    }
    #[cfg(windows)]
    {
        if let Some(p) = std::env::var_os("USERPROFILE").map(PathBuf::from) {
            dirs.push(p.join(".deno\\bin"));
            dirs.push(p.join(".bun\\bin"));
        }
        if let Some(p) = std::env::var_os("ProgramFiles").map(PathBuf::from) {
            dirs.push(p.join("nodejs"));
        }
    }
    dirs
}

fn find_exe(exe: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    let name = if cfg!(windows) { format!("{exe}.exe") } else { exe.to_owned() };
    dirs.iter().map(|d| d.join(&name)).find(|p| is_executable(p))
}

fn is_executable(p: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        p.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        p.is_file()
    }
}

/// The `--js-runtimes` value.
pub fn arg(rt: &JsRuntime) -> String {
    format!("{}:{}", rt.name, rt.path.display())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn override_forms() {
        let dirs: Vec<PathBuf> = Vec::new();
        assert_eq!(
            parse_override("node:/opt/node/bin/node", &dirs),
            Some(JsRuntime { name: "node".into(), path: "/opt/node/bin/node".into() })
        );
        assert_eq!(parse_override("deno", &dirs), None, "not found in no dirs");
        assert_eq!(detect(Some("none"), Path::new("/nonexistent")), None);
    }

    #[test]
    fn finds_runtime_in_bin_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let exe = tmp.path().join(if cfg!(windows) { "qjs.exe" } else { "qjs" });
        std::fs::write(&exe, b"#!/bin/sh\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let rt = detect(Some("quickjs"), tmp.path()).unwrap();
        assert_eq!(rt.name, "quickjs");
        assert_eq!(rt.path, exe);
        assert_eq!(arg(&rt), format!("quickjs:{}", exe.display()));
        // A path override is named after the executable.
        let rt = detect(Some(exe.to_str().unwrap()), Path::new("/nonexistent")).unwrap();
        assert_eq!(rt.name, "quickjs");
    }
}
