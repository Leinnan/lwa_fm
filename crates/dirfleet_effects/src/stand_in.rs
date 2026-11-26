//! Lets the native app's own tests stand in for the system. With
//! `DIRFLEET_SYSTEM_STAND_IN=<folder>` set, what would be handed to other
//! apps (open, Show in Finder, a terminal, Get Info) is written as a line to
//! `<folder>/system.log` instead, and `<folder>/Trash` is the Trash: items
//! are moved there, listed from there and emptied there. Finder, other apps
//! and the real Trash need permissions a test runner doesn't have.
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

const VAR: &str = "DIRFLEET_SYSTEM_STAND_IN";

/// The stand-in folder, when tests set one.
pub fn folder() -> Option<PathBuf> {
    std::env::var_os(VAR)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// The stand-in Trash, made when first asked for.
pub fn trash() -> Option<PathBuf> {
    let dir = folder()?.join("Trash");
    let _ = fs::create_dir_all(&dir);
    Some(dir)
}

/// Writes `line` to the log, when tests set a stand-in folder.
///
/// # Errors
/// When the log can't be written.
pub fn log(line: &str) -> Option<Result<(), String>> {
    let dir = folder()?;
    let written = fs::create_dir_all(&dir)
        .and_then(|()| {
            fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(dir.join("system.log"))
        })
        // In one write: handlers on different threads log at once, and a
        // line written in pieces lets another land in the middle of it.
        .and_then(|mut file| file.write_all(format!("{line}\n").as_bytes()));
    Some(written.map_err(|error| format!("Could not write the stand-in log: {error}")))
}

/// Moves `paths` into the stand-in Trash, renamed as Finder would when a
/// name is taken there.
///
/// # Errors
/// When an item can't be moved.
pub fn move_to_trash(trash: &Path, paths: &[PathBuf]) -> std::io::Result<()> {
    for path in paths {
        let name = path
            .file_name()
            .ok_or_else(|| std::io::Error::other("no file name"))?;
        let mut target = trash.join(name);
        let mut n = 2;
        while fs::symlink_metadata(&target).is_ok() {
            let stem = Path::new(name)
                .file_stem()
                .unwrap_or(name)
                .to_string_lossy();
            let ext = Path::new(name)
                .extension()
                .map(|ext| format!(".{}", ext.to_string_lossy()))
                .unwrap_or_default();
            target = trash.join(format!("{stem} {n}{ext}"));
            n += 1;
        }
        fs::rename(path, &target)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_taken_name_gets_a_number() {
        let dir = tempfile::tempdir().expect("temp dir");
        let trash = dir.path().join("Trash");
        fs::create_dir(&trash).expect("trash");
        for _ in 0..2 {
            let file = dir.path().join("a.txt");
            fs::write(&file, "x").expect("write");
            move_to_trash(&trash, &[file]).expect("trash it");
        }
        assert!(trash.join("a.txt").exists());
        assert!(trash.join("a 2.txt").exists());
        assert!(!dir.path().join("a.txt").exists());
    }
}
