//! Linux specifics. Download marks and the extended attributes in archives
//! are macOS's own, so the functions for them do nothing here.

use std::fs;
use std::path::Path;

pub(crate) fn quarantine(_path: &Path) -> Option<Vec<u8>> {
    None
}

pub(crate) fn set_quarantine(_path: &Path, _value: &[u8]) {}

pub(crate) fn set_file_quarantine(_file: &fs::File, _path: &Path, _value: &[u8]) {}

pub(crate) fn set_xattr(_path: &Path, _name: &str, _value: &[u8]) {}

pub(crate) fn xattrs(_path: &Path) -> Vec<(String, Vec<u8>)> {
    Vec::new()
}

/// Whether names that differ only in case are different files in `dir`. exFAT
/// and some network drives take them for one, so `dir` is looked up under its
/// name in capitals. When that says nothing, the answer is `false`, which
/// never lets one file replace another.
pub(crate) fn case_sensitive(dir: &Path) -> bool {
    let Some(name) = dir.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let capitals = name.to_ascii_uppercase();
    capitals != name && !dir.with_file_name(capitals).exists()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letter_case_is_told_from_the_folder_itself() {
        let root = tempfile::tempdir().expect("temp dir");
        let dir = root.path().join("staging");
        fs::create_dir(&dir).expect("folder");
        assert!(case_sensitive(&dir));
        // What a disk that ignores case answers.
        fs::create_dir(root.path().join("STAGING")).expect("folder");
        assert!(!case_sensitive(&dir));
        // No letters to tell by.
        assert!(!case_sensitive(&root.path().join("123")));
    }
}
