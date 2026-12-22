use std::path::{Path, PathBuf};

use crate::{
    app::{directory_view_settings::DirectoryViewSettings, dock::CurrentPath},
    data::files::is_hidden_entry,
};

use super::dock::TabData;

impl TabData {
    /// Shows `path`: the core keeps the history and selects what you came
    /// from.
    pub fn set_path(&mut self, path: impl Into<CurrentPath>) -> &CurrentPath {
        let path = match path.into() {
            CurrentPath::One(path) => CurrentPath::One(crate::helper::local_path(&path)),
            CurrentPath::Multiple(paths) => CurrentPath::Multiple(
                paths
                    .iter()
                    .map(|path| crate::helper::local_path(path))
                    .collect(),
            ),
            other => other,
        };
        self.current_path = path;
        if let Some(path) = self.current_path.get_path() {
            self.top_display_path.build(&path);
        } else if self.current_path.is_trash() {
            self.top_display_path = crate::app::top_bottom::TopDisplayPath::default();
        }
        &self.current_path
    }

    /// Takes `view`, the core's view of the tab's folder.
    pub fn update_settings(&mut self, view: dirfleet_core::app::FolderView) {
        self.folder_view = view;
        self.show_hidden = view.show_hidden;
        self.display_type = view.display;
        if let Some(path) = self.current_path.get_path() {
            self.top_display_path.build(&path);
        }
    }

    /// How the tab's folder is sorted, as egui's own sorting takes it.
    pub fn view_settings(&self) -> DirectoryViewSettings {
        DirectoryViewSettings::from(self.folder_view)
    }

    /// Shows the core's rows.
    pub fn set_rows(&mut self, rows: dirfleet_core::app::SharedListing) {
        self.rows = rows;
    }

    /// Show `entries` in the given order, unfiltered (tests and fixtures).
    #[cfg(test)]
    pub fn set_entries(&mut self, entries: &[crate::data::files::DirEntry]) {
        let listing = std::sync::Arc::new(crate::data::files::Listing::from_entries(entries));
        let order: Vec<u32> = (0..listing.len() as u32).collect();
        self.set_rows(dirfleet_core::app::SharedListing {
            listing,
            order: order.into(),
        });
    }

    pub fn deep_or_multiple_paths(&self) -> bool {
        // The Recycle Bin shows where each item was deleted from.
        self.current_path.multiple_paths()
            || self.current_path.is_trash()
            || self.search.as_ref().map_or(1, |search| search.depth) > 1
            || self
                .search
                .as_ref()
                .is_some_and(|s| s.extra_dirs().next().is_some())
    }
}

/// Reads every root `depth` levels deep into one listing, as the core's
/// walk does: for the tests of what a deep search finds.
#[cfg(test)]
pub fn read_directory(
    paths: &[PathBuf],
    depth: usize,
    show_hidden: bool,
    cancel: &std::sync::atomic::AtomicBool,
) -> std::sync::Arc<crate::data::files::Listing> {
    walk_roots(paths, depth, show_hidden, cancel).listing
}

#[cfg(test)]
fn walk_roots(
    paths: &[PathBuf],
    depth: usize,
    show_hidden: bool,
    cancel: &std::sync::atomic::AtomicBool,
) -> dirfleet_effects::walk::WalkResult {
    let mut roots: Vec<PathBuf> = paths
        .iter()
        .map(|path| crate::helper::normalize_path(path))
        .collect();
    roots.sort();
    roots.dedup();
    dirfleet_effects::walk::walk(
        &roots,
        depth.max(1),
        show_hidden,
        cancel,
        dirfleet_effects::walk::WalkOptions::default(),
        &|_| {},
    )
}

/// Immediate sub-directories of `path` as `(name, path)`, sorted by path.
/// Uses the directory listing's file type only (no per-entry `metadata`).
pub fn child_directories(path: &Path, show_hidden: bool) -> Vec<(String, PathBuf)> {
    type Reader = fn(&Path, &mut dyn FnMut(&crate::fs_enum::RawEntry<'_>)) -> std::io::Result<()>;
    let collect = |read: Reader| {
        let mut children: Vec<(String, PathBuf)> = Vec::new();
        read(path, &mut |entry| {
            if !entry.is_dir() || entry.is_package() {
                return;
            }
            let name = entry.name.to_string_lossy().into_owned();
            if show_hidden || !is_hidden_entry(&name, &entry.metadata()) {
                let child = path.join(&name);
                children.push((name, child));
            }
        })
        .map(|()| children)
    };
    let mut children = collect(crate::fs_enum::enumerate)
        .or_else(|_| collect(crate::fs_enum::enumerate_std))
        .unwrap_or_default();
    children.sort_by(|a, b| a.1.cmp(&b.1));
    children
}

#[cfg(test)]
mod tests {
    use crate::data::files::{DirEntry, Listing};

    use crate::app::Search;

    /// What the core shows of `listing`, as listing indices in their order.
    fn shown(listing: &Listing, show_hidden: bool, search: Option<&Search>) -> Vec<u32> {
        let view = dirfleet_core::app::ListView {
            sort: crate::app::Sort::Name,
            invert: false,
            show_hidden,
            filter: search.cloned().map(std::sync::Arc::new),
        };
        let mut rows = dirfleet_effects::display_order(listing, &view);
        rows.sort_unstable();
        rows
    }

    #[test]
    fn the_core_shows_matches_from_every_folder_alike() {
        let listing = Listing::from_entries(&[
            DirEntry::test_new("/fav/file_report.txt"),
            DirEntry::test_new("/fav/subdir/report.txt"),
            DirEntry::test_new("/fav/notes.txt"),
            DirEntry::test_new("/fav/subdir/deep/report.txt"),
        ]);

        let visible = shown(&listing, true, None);
        assert_eq!(visible.len(), 4, "no search should include all entries");

        let search = Search {
            value: "report".to_string(),
            depth: 2,
            ..Default::default()
        };
        assert_eq!(shown(&listing, true, Some(&search)), [0, 1, 3]);

        let search = Search {
            value: "notes".to_string(),
            depth: 2,
            ..Default::default()
        };
        assert_eq!(shown(&listing, true, Some(&search)), [2]);
    }

    #[test]
    fn the_core_hides_hidden_files() {
        let listing = Listing::from_entries(&[
            DirEntry::test_new("/fav/.hidden.txt"),
            DirEntry::test_new("/fav/visible.txt"),
            DirEntry::test_new("/fav/subdir/.hidden.txt"),
        ]);
        assert_eq!(shown(&listing, false, None), [1]);
    }

    #[test]
    fn the_core_hides_attribute_hidden_entries() {
        let mut hidden = DirEntry::test_new("/fav/desktop.ini");
        hidden.meta.flags = crate::data::files::EntryFlags::SYSTEM;
        let listing = Listing::from_entries(&[hidden, DirEntry::test_new("/fav/normal.txt")]);
        assert_eq!(shown(&listing, false, None), [1]);
        assert_eq!(shown(&listing, true, None), [0, 1]);
    }

    #[cfg(windows)]
    #[test]
    fn deep_walk_and_children_skip_attribute_hidden_dirs() {
        let root = unique_test_dir("attr_hidden");
        std::fs::create_dir_all(root.join("secret/inner")).expect("create tree");
        std::fs::create_dir_all(root.join("open")).expect("create open dir");
        std::fs::write(root.join("secret/inner/x.txt"), b"x").expect("write");
        let status = std::process::Command::new("attrib")
            .arg("+h")
            .arg(root.join("secret"))
            .status()
            .expect("attrib");
        assert!(status.success());
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let names = |hidden: bool| {
            let listing = super::read_directory(std::slice::from_ref(&root), 4, hidden, &cancel);
            let mut names: Vec<String> = listing
                .iter()
                .map(|entry| entry.file_name.to_owned())
                .collect();
            names.sort();
            names
        };
        assert_eq!(names(false), ["open"]);
        assert_eq!(names(true), ["inner", "open", "secret", "x.txt"]);
        let children: Vec<String> = super::child_directories(&root, false)
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        assert_eq!(children, ["open"]);
        assert_eq!(super::child_directories(&root, true).len(), 2);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn filter_is_case_insensitive_including_unicode() {
        let listing = Listing::from_entries(&[
            DirEntry::test_new("/fav/file_report.txt"),
            DirEntry::test_new("/fav/.hidden_report.txt"),
            DirEntry::test_new("/fav/notes.txt"),
            DirEntry::test_new("/fav/REPORT_final.txt"),
            DirEntry::test_new("/fav/ŻÓŁW.txt"),
        ]);
        let search = |value: &str| Search {
            value: value.to_string(),
            ..Default::default()
        };
        assert_eq!(shown(&listing, false, Some(&search("report"))), [0, 3]);
        assert_eq!(shown(&listing, false, Some(&search("żółw"))), [4]);
        let sensitive = Search {
            case_sensitive: true,
            ..search("REPORT")
        };
        assert_eq!(shown(&listing, false, Some(&sensitive)), [3]);
    }

    fn unique_test_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "lwa_fm_{name}_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("system time before unix epoch")
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("create temp test dir");
        crate::helper::normalize_path(&dir)
    }

    #[test]
    fn deep_walk_respects_depth_hidden_and_nested_roots() {
        let root = unique_test_dir("deep_walk");
        std::fs::create_dir_all(root.join("a/b/c")).expect("create tree");
        std::fs::create_dir_all(root.join(".hidden")).expect("create hidden dir");
        for file in [
            "top.txt",
            "a/one.txt",
            "a/b/two.txt",
            "a/b/c/three.txt",
            ".hidden/x.txt",
        ] {
            std::fs::write(root.join(file), b"x").expect("write tree file");
        }
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let names = |depth: usize, hidden: bool, roots: &[std::path::PathBuf]| {
            let listing = super::read_directory(roots, depth, hidden, &cancel);
            let mut names: Vec<String> = listing
                .iter()
                .map(|entry| entry.file_name.to_owned())
                .collect();
            names.sort();
            names
        };
        let roots = [root.clone()];
        // `depth` matches exact traversal levels: 1 = root only, 2 = root +
        // immediate subfolders, 3 = root + 2 subfolder levels, UNLIMITED = all.
        assert_eq!(names(1, false, &roots), ["a", "top.txt"]);
        assert_eq!(names(2, false, &roots), ["a", "b", "one.txt", "top.txt"]);
        assert_eq!(
            names(3, false, &roots),
            ["a", "b", "c", "one.txt", "top.txt", "two.txt"]
        );
        assert!(names(3, true, &roots).contains(&"x.txt".to_owned()));
        assert!(
            names(crate::app::search::UNLIMITED_DEPTH, false, &roots)
                .contains(&"three.txt".to_owned())
        );
        // A nested root adds nothing (and no duplicates).
        let nested = [root.clone(), root.join("a")];
        assert_eq!(names(3, false, &nested), names(3, false, &roots));
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(windows)]
    #[test]
    fn deep_walk_reports_followed_junctions_once_and_survives_loops() {
        let root = unique_test_dir("junctions");
        let outside = unique_test_dir("junction_target");
        std::fs::write(outside.join("far.txt"), b"x").expect("write target file");
        std::fs::create_dir_all(root.join("sub")).expect("create sub");
        let mklink = |link: &std::path::Path, target: &std::path::Path| {
            let out = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(link)
                .arg(target)
                .output()
                .expect("mklink");
            assert!(out.status.success(), "{out:?}");
        };
        mklink(&root.join("to_outside"), &outside);
        mklink(&root.join("sub").join("again"), &outside);
        // A loop back to the root must terminate.
        mklink(&root.join("sub").join("loop"), &root);
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let result = super::walk_roots(std::slice::from_ref(&root), 6, false, &cancel);
        let outside = crate::helper::normalize_path(&outside);
        let root_norm = crate::helper::normalize_path(&root);
        assert_eq!(
            result
                .linked_dirs
                .iter()
                .filter(|dir| **dir == outside)
                .count(),
            1,
            "{:?}",
            result.linked_dirs
        );
        assert!(result.linked_dirs.contains(&root_norm));
        assert!(
            result
                .listing
                .iter()
                .any(|entry| entry.file_name == "far.txt")
        );
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&outside);
    }

    /// Build a file entry with explicit size and modification/creation times so
    /// the numeric sort keys can be exercised (`DirEntry::test_new` zeroes them).
    fn entry_with(name: &str, size: u64, modified: u32, created: u32) -> DirEntry {
        use crate::data::time::TimestampSeconds;
        let mut entry = DirEntry::test_new(&format!("/d/{name}"));
        entry.meta.size = size;
        let ts = |secs: u32| {
            TimestampSeconds::from(
                std::time::UNIX_EPOCH + std::time::Duration::from_secs(u64::from(secs)),
            )
        };
        entry.meta.modified_at = ts(modified);
        entry.meta.created_at = ts(created);
        entry
    }

    fn entry_accessed(name: &str, accessed: u32) -> DirEntry {
        let mut entry = entry_with(name, 0, 0, 0);
        entry.meta.accessed_at = crate::data::time::TimestampSeconds::from(
            std::time::UNIX_EPOCH + std::time::Duration::from_secs(u64::from(accessed)),
        );
        entry
    }

    fn sorted_names(
        entries: &[DirEntry],
        sorting: super::super::Sort,
        invert: bool,
    ) -> Vec<String> {
        let listing = Listing::from_entries(entries);
        let history = crate::app::open_history::history();
        dirfleet_effects::sort::sort_order(&listing, sorting, invert, &*history)
            .into_iter()
            .map(|index| listing.name(index as usize).to_owned())
            .collect()
    }

    #[test]
    fn sort_by_name_alphabetical_and_inverted() {
        let entries = [
            entry_with("c.txt", 0, 0, 0),
            entry_with("a.txt", 0, 0, 0),
            entry_with("b.txt", 0, 0, 0),
        ];
        assert_eq!(
            sorted_names(&entries, super::super::Sort::Name, false),
            ["a.txt", "b.txt", "c.txt"]
        );
        assert_eq!(
            sorted_names(&entries, super::super::Sort::Name, true),
            ["c.txt", "b.txt", "a.txt"]
        );
    }

    #[test]
    fn sort_keeps_directories_first() {
        let mut dir = entry_with("zeta", 0, 0, 0);
        dir.meta.entry_type = crate::data::files::EntryType::Directory;
        let entries = [entry_with("alpha", 9, 0, 0), dir];
        assert_eq!(
            sorted_names(&entries, super::super::Sort::Name, false),
            ["zeta", "alpha"]
        );
        assert_eq!(
            sorted_names(&entries, super::super::Sort::Size, true),
            ["zeta", "alpha"]
        );
    }

    #[test]
    fn sort_by_size_ascending_and_inverted() {
        let entries = [
            entry_with("big", 300, 0, 0),
            entry_with("small", 100, 0, 0),
            entry_with("mid", 200, 0, 0),
        ];
        assert_eq!(
            sorted_names(&entries, super::super::Sort::Size, false),
            ["small", "mid", "big"]
        );
        assert_eq!(
            sorted_names(&entries, super::super::Sort::Size, true),
            ["big", "mid", "small"]
        );
    }

    #[test]
    fn sort_by_modified_ascending_and_inverted() {
        let entries = [
            entry_with("newest", 0, 30, 0),
            entry_with("oldest", 0, 10, 0),
            entry_with("middle", 0, 20, 0),
        ];
        assert_eq!(
            sorted_names(&entries, super::super::Sort::Modified, false),
            ["oldest", "middle", "newest"]
        );
        assert_eq!(
            sorted_names(&entries, super::super::Sort::Modified, true),
            ["newest", "middle", "oldest"]
        );
    }

    #[test]
    fn opening_in_the_app_beats_an_older_access_time() {
        let mut entries = [
            entry_accessed("recent_atime", 30),
            entry_accessed("opened_here", 10),
        ];
        for entry in &mut entries {
            entry.dir = std::sync::Arc::from("/sort_history_date");
        }
        crate::app::open_history::record(
            &egui::Context::default(),
            std::path::Path::new("/sort_history_date/opened_here"),
        );
        assert_eq!(
            sorted_names(&entries, super::super::Sort::Accessed, true),
            ["opened_here", "recent_atime"]
        );
    }

    #[test]
    fn times_opened_sorts_by_count_then_recency() {
        let mut entries = [
            entry_accessed("never", 50),
            entry_accessed("once", 10),
            entry_accessed("twice", 10),
            entry_accessed("never_older", 20),
        ];
        for entry in &mut entries {
            entry.dir = std::sync::Arc::from("/sort_history_count");
        }
        crate::app::open_history::record(
            &egui::Context::default(),
            std::path::Path::new("/sort_history_count/once"),
        );
        crate::app::open_history::record(
            &egui::Context::default(),
            std::path::Path::new("/sort_history_count/twice"),
        );
        crate::app::open_history::record(
            &egui::Context::default(),
            std::path::Path::new("/sort_history_count/twice"),
        );
        assert_eq!(
            sorted_names(&entries, super::super::Sort::MostOpened, true),
            ["twice", "once", "never", "never_older"]
        );
    }

    #[test]
    fn sort_by_accessed_ascending_and_inverted() {
        let entries = [
            entry_accessed("recent", 30),
            entry_accessed("stale", 10),
            entry_accessed("middle", 20),
        ];
        assert_eq!(
            sorted_names(&entries, super::super::Sort::Accessed, false),
            ["stale", "middle", "recent"]
        );
        assert_eq!(
            sorted_names(&entries, super::super::Sort::Accessed, true),
            ["recent", "middle", "stale"]
        );
    }
}
