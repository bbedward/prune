//! Putting a verified download in this copy's place. Everything is staged in a folder beside the
//! target, on the same disk, so the last step is a rename: the `.app` bundle is swapped with
//! `renamex_np(RENAME_SWAP)` on macOS, the AppImage renamed over on Linux, and on Windows the
//! running exe is renamed aside (Windows allows that) and the new one renamed into its place.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::{Error, Result, Staged};

/// The prefix of the staging folders beside the target.
const WORK_PREFIX: &str = ".prune-update-";

/// Why this copy can't replace itself, if it can't.
pub fn obstacle() -> Option<&'static str> {
    if crate::default_asset_name().is_none() {
        return Some("there is no release for this system");
    }
    let target = match target() {
        Ok(target) => target,
        Err(obstacle) => return Some(obstacle),
    };
    let parent = target.parent()?;
    let probe = parent.join(format!("{WORK_PREFIX}probe-{}", std::process::id()));
    if std::fs::create_dir(&probe).is_err() {
        return Some("the folder Prune is in isn't writable");
    }
    let _ = std::fs::remove_dir(&probe);
    None
}

/// What an update replaces: the `.app` on macOS, the AppImage on Linux, the exe on Windows.
pub fn target() -> std::result::Result<PathBuf, &'static str> {
    if cfg!(target_os = "linux") {
        let image = std::env::var_os("APPIMAGE").ok_or("this copy isn't an AppImage")?;
        return Ok(PathBuf::from(image));
    }
    let exe = std::env::current_exe().map_err(|_| "this copy can't find itself")?;
    let exe = exe.canonicalize().unwrap_or(exe);
    if !cfg!(target_os = "macos") {
        return Ok(exe);
    }
    if exe.to_string_lossy().contains("/AppTranslocation/") {
        return Err("macOS runs this copy from a read-only place; move Prune to Applications");
    }
    let bundle = exe
        .ancestors()
        .nth(3)
        .ok_or("this copy isn't in an app bundle")?;
    if bundle
        .extension()
        .is_none_or(|extension| extension != "app")
    {
        return Err("this copy isn't in an app bundle");
    }
    Ok(bundle.to_path_buf())
}

/// A fresh staging folder beside `target`.
pub(crate) fn work_dir(target: &Path) -> Result<PathBuf> {
    let parent = target
        .parent()
        .ok_or(Error::Obstacle("the target has no folder"))?;
    let work = parent.join(format!("{WORK_PREFIX}{}", std::process::id()));
    if work.exists() {
        std::fs::remove_dir_all(&work)?;
    }
    std::fs::create_dir_all(&work)?;
    Ok(work)
}

/// Removes what an earlier update left: staging folders of other runs, and on Windows the exe it
/// replaced. Call it once at launch; `Updater::auto` does.
pub fn cleanup() {
    let Ok(target) = target() else { return };
    let Some(parent) = target.parent() else {
        return;
    };
    let ours = format!("{WORK_PREFIX}{}", std::process::id());
    if let Ok(entries) = std::fs::read_dir(parent) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with(WORK_PREFIX) && name != ours {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }
    if cfg!(windows) {
        let _ = std::fs::remove_file(old_exe(&target));
    }
}

/// The new copy, ready to be renamed into place, from the downloaded `file`.
pub(crate) fn unpack(file: &Path, work: &Path) -> Result<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let unzipped = work.join("unzipped");
        let status = Command::new("/usr/bin/ditto")
            .arg("-x")
            .arg("-k")
            .arg(file)
            .arg(&unzipped)
            .status()?;
        if !status.success() {
            return Err(Error::NotPrune("it can't be unzipped".into()));
        }
        let app = unzipped.join("Prune.app");
        if !app.join("Contents/MacOS/prune").is_file() {
            return Err(Error::NotPrune("there is no Prune.app in it".into()));
        }
        Ok(app)
    }
    #[cfg(windows)]
    {
        use std::io::Read as _;
        let mut zip = zip::ZipArchive::new(std::fs::File::open(file)?)
            .map_err(|error| Error::NotPrune(error.to_string()))?;
        let mut exe = zip
            .by_name("prune.exe")
            .map_err(|_| Error::NotPrune("there is no prune.exe in it".into()))?;
        let mut bytes = Vec::new();
        exe.read_to_end(&mut bytes)?;
        let fresh = work.join("prune.exe");
        std::fs::write(&fresh, bytes)?;
        Ok(fresh)
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = work;
        std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o755))?;
        Ok(file.to_path_buf())
    }
}

/// Puts the staged copy in the target's place, then removes the staging folder.
pub(crate) fn replace(staged: &Staged) -> Result<()> {
    let work = staged.path.ancestors().find(|path| {
        path.file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with(WORK_PREFIX))
    });
    let replaced = swap(&staged.path, &staged.target);
    if let Some(work) = work {
        let _ = std::fs::remove_dir_all(work);
    }
    replaced
}

#[cfg(target_os = "macos")]
fn swap(fresh: &Path, target: &Path) -> Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt as _;
    unsafe extern "C" {
        fn renamex_np(
            from: *const std::ffi::c_char,
            to: *const std::ffi::c_char,
            flags: std::ffi::c_uint,
        ) -> i32;
    }
    const RENAME_SWAP: std::ffi::c_uint = 0x2;
    if !target.exists() {
        return Ok(std::fs::rename(fresh, target)?);
    }
    let from = CString::new(fresh.as_os_str().as_bytes())
        .map_err(|_| Error::Obstacle("a path has a nul in it"))?;
    let to = CString::new(target.as_os_str().as_bytes())
        .map_err(|_| Error::Obstacle("a path has a nul in it"))?;
    // SAFETY: both are valid C strings that live through the call.
    if unsafe { renamex_np(from.as_ptr(), to.as_ptr(), RENAME_SWAP) } != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}

#[cfg(windows)]
fn swap(fresh: &Path, target: &Path) -> Result<()> {
    let old = old_exe(target);
    let _ = std::fs::remove_file(&old);
    if target.exists() {
        std::fs::rename(target, &old)?;
    }
    if let Err(error) = std::fs::rename(fresh, target) {
        let _ = std::fs::rename(&old, target);
        return Err(error.into());
    }
    Ok(())
}

#[cfg(not(any(target_os = "macos", windows)))]
fn swap(fresh: &Path, target: &Path) -> Result<()> {
    Ok(std::fs::rename(fresh, target)?)
}

/// Where Windows' replaced exe waits to be removed at the next launch.
fn old_exe(target: &Path) -> PathBuf {
    let mut name = target.as_os_str().to_owned();
    name.push(".old");
    PathBuf::from(name)
}

/// Starts `target` once this process has exited.
pub(crate) fn relaunch(target: &Path) -> Result<()> {
    let pid = std::process::id().to_string();
    let mut command = if cfg!(windows) {
        let script = format!(
            "Wait-Process -Id {pid} -ErrorAction SilentlyContinue; Start-Process -FilePath '{}'",
            target.display().to_string().replace('\'', "''")
        );
        let mut command = Command::new("powershell.exe");
        command.args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &script]);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt as _;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        command
    } else {
        let open = if cfg!(target_os = "macos") {
            "exec /usr/bin/open \"$1\""
        } else {
            "exec \"$1\""
        };
        let mut command = Command::new("/bin/sh");
        command
            .arg("-c")
            .arg(format!(
                "while kill -0 \"$0\" 2>/dev/null; do sleep 0.2; done; {open}"
            ))
            .arg(&pid)
            .arg(target);
        command
    };
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    Ok(())
}
