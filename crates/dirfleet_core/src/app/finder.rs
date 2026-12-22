//! A tab's search (`docs/crux-migration/search.md`): typing filters the
//! listing the tab has, and the folders are read again only when what is read
//! changes (subfolders, `in:` folders, hidden items while walking). Typing is
//! recorded in history after a pause; chips and options at once.
use std::sync::Arc;

use crux_core::Command;
use crux_core::capability::Operation;
use crux_core::render::render;
use facet::Facet;
use serde::{Deserialize, Serialize};

use super::{
    DirFleet, Effect, Event, ListDirOutput, ListView, Model, Tab, Watch, WatchEvent, tab_id,
};
use crate::CurrentPath;
use crate::history::HistoryEntry;
use crate::location::Location;
use crate::search::filter::{Highlights, pattern_error};
use crate::search::{Age, Chip, Cmp, FileKind, MatchMode, Search, query};

/// How long typing must pause before it is recorded in history.
const TYPING_COMMIT_MILLIS: u64 = 700;
/// Maximum number of recent searches remembered across launches.
const MAX_RECENT_SEARCHES: usize = 20;

/// A recent search query exposed to shells for autocomplete.
#[derive(Facet, Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
pub struct RecentSearchView {
    pub query: String,
    pub favorites: bool,
    pub depth: u32,
}

/// Read `roots` and their subfolders `depth` levels deep, handing over what
/// was found so far, then all of it. Stopped by [`StopWalk`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchWalk {
    pub id: u64,
    pub roots: Vec<String>,
    pub depth: u32,
    pub view: ListView,
    /// The committed search, when it reads file contents: only files that
    /// match it, contents included, are handed over.
    pub content: Option<Arc<Search>>,
    /// Leave out what `.gitignore` files ignore, and `.git` folders.
    pub skip_ignored: bool,
}

/// The first line of a file that a content search matched.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct MatchLine {
    /// The line's number, from 1.
    pub line: u32,
    /// The line, without the space around it, cut when it is long.
    pub text: String,
    /// Bytes `start..end` of `text` are what matched.
    pub start: u32,
    pub end: u32,
}

impl Operation for SearchWalk {
    type Output = WalkUpdate;
}

/// Part of a walk's results, or all of them once `done`. Opaque to facet:
/// it never leaves the core.
#[derive(Clone, Debug, PartialEq, Eq, Facet)]
#[facet(opaque)]
pub struct WalkUpdate {
    pub output: ListDirOutput,
    pub done: bool,
    /// The first root as the file system names it (symlinks resolved), which
    /// the entries' folders are below.
    pub root: String,
    /// The matching line of each entry of the listing, while file contents
    /// are searched; empty otherwise.
    pub matched: Arc<Vec<MatchLine>>,
    /// How many files' contents were read so far.
    pub scanned: u64,
}

/// Stop the walk `id`, telling the handler too (crux #622).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StopWalk {
    pub id: u64,
}

impl Operation for StopWalk {
    type Output = ();
}

/// The time now in Unix seconds, then again every so often, for dates
/// shown as "3 days ago": the core never reads the clock.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Clock;

impl Operation for Clock {
    type Output = u64;
}

/// Answer after `millis` milliseconds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Delay {
    pub millis: u64,
}

impl Operation for Delay {
    type Output = ();
}

/// A tab's search, for its search bar.
#[derive(Facet, Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "what a shell draws, flag by flag"
)]
pub struct SearchView {
    /// The text being typed.
    pub text: String,
    pub chips: Vec<ChipView>,
    pub case_sensitive: bool,
    /// 1 searches the folder itself; more also searches subfolders.
    pub depth: u32,
    /// Names match when any word does, not all.
    pub any: bool,
    /// Folders are still being read; `StopSearch` keeps what was found.
    pub searching: bool,
    /// The tokens of the preset filters in use, to check them in menus.
    pub filters_on: Vec<String>,
    /// What is searched: the tab's folder or the favorites.
    pub scope: SearchScope,
    /// Nothing matched in the folder alone: offer "Search subfolders"
    /// (`SetSearchDepth` to [`WIDER_DEPTH`]).
    pub offer_subfolders: bool,
    /// ... and "Search favorites" (`SetSearchFavorites`), when there are some.
    pub offer_favorites: bool,
    /// The typed text holds a `content:` term, which searches nothing until
    /// Enter commits it.
    pub content_pending: bool,
    /// What `.gitignore` files ignore is left out (`SetSearchIgnored`).
    pub skip_ignored: bool,
    /// Reverse the entire active filter so non-matching items are shown.
    pub invert: bool,
    /// How many files' contents were read, while contents are searched.
    pub scanned: u32,
    /// Scope is Favorites or custom folders, with no query or filter yet:
    /// no walk runs until the user enters one.
    pub awaiting_query: bool,
    /// The last walk was stopped by the user before completing (`ResumeSearch` restarts it).
    pub stopped: bool,
    /// Subfolder recursion has no depth limit.
    pub unlimited: bool,
    /// Number of folders searched when in a multi-folder scope.
    pub folder_count: u32,
    /// Human-readable label for the active scope ("This folder", "Favorites", "3 folders").
    pub scope_name: String,
    /// Name of the folder closing search returns to.
    pub origin_title: String,
}

/// How deep "Search subfolders" looks, as egui's.
pub const WIDER_DEPTH: u32 = 4;

/// One line of the search syntax help.
#[derive(Facet, Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct SearchHelpRow {
    pub example: String,
    pub meaning: String,
}

pub(super) fn search_help() -> Vec<SearchHelpRow> {
    query::HELP
        .iter()
        .map(|(example, meaning)| SearchHelpRow {
            example: (*example).to_owned(),
            meaning: (*meaning).to_owned(),
        })
        .collect()
}

#[derive(Facet, Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[repr(C)]
pub enum SearchScope {
    #[default]
    Folder,
    Favorites,
}

#[derive(Facet, Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
pub struct ChipView {
    /// The chip as it is typed (`ext:pdf`, `"two words"`).
    pub token: String,
    /// Why the chip's pattern is broken, if it is.
    pub error: Option<String>,
}

/// A submenu of preset filters ("Type", "Modified", "Size").
#[derive(Facet, Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
pub struct FilterGroup {
    pub label: String,
    pub choices: Vec<FilterChoice>,
}

/// A preset filter: `token` is what `ToggleSearchFilter` takes.
#[derive(Facet, Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
pub struct FilterChoice {
    pub label: String,
    pub token: String,
}

/// The preset filters, as egui's "+ Filter" menu offers them.
pub(super) fn filter_groups() -> Vec<FilterGroup> {
    let choice = |label: &str, chip: Chip| FilterChoice {
        label: label.to_owned(),
        token: query::chip_token(&chip),
    };
    let ages = |chip: fn(Age) -> Chip| {
        Age::ALL
            .into_iter()
            .map(|age| choice(age.label(), chip(age)))
            .collect()
    };
    vec![
        FilterGroup {
            label: "Type".into(),
            choices: FileKind::ALL
                .into_iter()
                .map(|kind| choice(kind.label(), Chip::Kind(vec![kind])))
                .collect(),
        },
        FilterGroup {
            label: "Modified".into(),
            choices: ages(Chip::Modified),
        },
        FilterGroup {
            label: "Opened".into(),
            choices: ages(Chip::Opened),
        },
        FilterGroup {
            label: "Size".into(),
            choices: [
                ("Under 1 MB", Cmp::Less, 1 << 20),
                ("Over 10 MB", Cmp::Greater, 10 << 20),
                ("Over 100 MB", Cmp::Greater, 100 << 20),
                ("Over 1 GB", Cmp::Greater, 1 << 30),
            ]
            .into_iter()
            .map(|(label, cmp, bytes)| choice(label, Chip::Size { cmp, bytes }))
            .collect(),
        },
    ]
}

/// Whether the preset `chip` is in use: one of the Type chip's kinds, or a
/// chip of its own.
fn preset_on(search: &Search, chip: &Chip) -> bool {
    match chip {
        Chip::Kind(kinds) => search.chips.iter().any(|old| match old {
            Chip::Kind(used) => kinds.iter().all(|kind| used.contains(kind)),
            _ => false,
        }),
        chip => search.chips.contains(chip),
    }
}

/// Bytes `start..end` of a name.
#[derive(Facet, Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct TextRange {
    pub start: u32,
    pub end: u32,
}

/// What a tab's listing is read from: re-read when it changes, re-ordered
/// otherwise.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ReadKey {
    roots: Vec<String>,
    /// Folders other than the tab's own (the favorites).
    scoped: bool,
    depth: usize,
    /// Only a walk reads hidden folders differently.
    show_hidden: bool,
    /// The committed search, when it reads file contents: any change to it
    /// reads them again.
    content: Option<Arc<Search>>,
    /// Only a walk leaves out what `.gitignore` files ignore.
    skip_ignored: bool,
}

impl ReadKey {
    /// One folder, read by itself.
    const fn is_flat(&self) -> bool {
        self.roots.len() == 1 && self.depth <= 1 && !self.scoped && self.content.is_none()
    }

    /// Whether file contents are searched.
    pub(super) const fn has_content(&self) -> bool {
        self.content.is_some()
    }
}

impl Tab {
    /// How the tab's listing is shown: its folder's view and its search.
    pub(super) fn list_view(&self) -> ListView {
        ListView {
            filter: self.filter.clone(),
            ..self.view.list_view()
        }
    }

    /// Replaces the search, and the filter listings are made with.
    pub(super) fn set_search(&mut self, search: Option<Search>) {
        // A search that closes leaves its options for the next one
        // (`Event::OpenSearch`).
        if search.is_none()
            && let Some(old) = &self.search
        {
            self.closed_search = Some(Search {
                value: String::new(),
                chips: Vec::new(),
                invert: false,
                saved_from: None,
                ..old.clone()
            });
        }
        self.filter = search
            .as_ref()
            .filter(|search| search.has_query())
            .map(|search| Arc::new(search.clone()));
        self.search = search;
    }

    /// What the tab reads now; `None` for the Trash, an empty tab, or a
    /// scoped search (Favorites / custom folders) waiting for a query.
    pub(super) fn read_key(&self) -> Option<ReadKey> {
        // Folders shown instead of the tab's own need no folder of its own.
        let path = match (&self.path, &self.scope) {
            (Some(path), _) => path.clone(),
            (None, Some(_)) => String::new(),
            (None, None) => return None,
        };
        // Never walk Favorites / custom folders with no query or filter.
        if self.scope.is_some()
            && self
                .filter
                .as_deref()
                .is_none_or(|search| !search.has_scope_query())
        {
            return None;
        }
        // Inside an archive only the folder shown is searched.
        if !self.is_local() {
            return Some(ReadKey {
                roots: vec![path],
                scoped: false,
                depth: 1,
                show_hidden: false,
                content: None,
                skip_ignored: false,
            });
        }
        // Subfolders and `in:` folders are read only while there is a query,
        // so an empty search shows the folder itself.
        let search = self.filter.as_deref();
        let scoped = self.scope.is_some();
        let mut roots = self.scope.clone().unwrap_or_else(|| vec![path]);
        roots.extend(
            search
                .into_iter()
                .flat_map(Search::extra_dirs)
                .map(|dir| dir.to_string_lossy().into_owned()),
        );
        let depth = search.map_or(1, |search| search.depth.max(1));
        // Contents are read for the committed chips alone: text still
        // being typed only narrows what was found.
        let content = search
            .filter(|search| search.has_content())
            .map(|search| Arc::new(search.committed()));
        let mut key = ReadKey {
            roots,
            scoped,
            depth,
            show_hidden: false,
            content,
            skip_ignored: false,
        };
        let flat = key.is_flat();
        key.show_hidden = !flat && self.view.show_hidden;
        key.skip_ignored = !flat && search.is_some_and(|search| search.skip_ignored);
        Some(key)
    }

    /// File contents are searched, so rows show the line that matched.
    pub(super) fn shows_matches(&self) -> bool {
        self.read.as_ref().is_some_and(ReadKey::has_content)
    }

    /// The matching line of the listing's entry `entry`, while file contents
    /// are searched.
    pub(super) fn match_line(&self, entry: usize) -> Option<&MatchLine> {
        // One for each entry, or they belong to another listing.
        (self.matched.len() == self.listing.len())
            .then(|| self.matched.get(entry))
            .flatten()
            .filter(|found| found.line > 0)
    }

    /// Results come from more than one folder, so rows say which.
    pub(super) fn shows_folders(&self) -> bool {
        self.results.is_some() || self.read.as_ref().is_some_and(|key| !key.is_flat())
    }

    /// Where the tab is; `None` for the Trash and an empty tab.
    pub(super) fn location(&self) -> Option<Location> {
        self.path.as_deref().map(Location::parse)
    }

    /// Where the row at `row` is: below the tab's folder, or in its own
    /// folder when results come from several.
    pub(super) fn row_location(&self, row: usize) -> Option<Location> {
        let entry = *self.order.get(row)? as usize;
        if self.shows_folders() {
            let found = self.listing.entry(entry);
            let (dir, name) = found.get_splitted_path();
            return Some(Location::parse(dir).join(name));
        }
        Some(self.location()?.join(self.listing.name(entry)))
    }

    /// The path of the row at `row`, when it is a file or folder on this
    /// machine. A row inside an archive or on a server has none, so whatever
    /// works on paths leaves such rows alone.
    pub(super) fn row_path(&self, row: usize) -> Option<std::path::PathBuf> {
        match self.row_location(row)? {
            Location::Local(path) => Some(std::path::PathBuf::from(path)),
            _ => None,
        }
    }

    /// The row at `row` as file operations name it: its path on this
    /// machine, or its location on a server. `None` inside an archive,
    /// where nothing can be changed.
    pub(super) fn row_op_path(&self, row: usize) -> Option<std::path::PathBuf> {
        match self.row_location(row)? {
            Location::Local(path) => Some(std::path::PathBuf::from(path)),
            Location::Archive { .. } => None,
            server @ Location::Remote { .. } => Some(std::path::PathBuf::from(server.to_string())),
        }
    }

    /// Stops the running walk, telling the handler too (crux #622).
    pub(super) fn stop_walk(&mut self) -> Command<Effect, Event> {
        match self.walk.take() {
            Some((id, handle)) => {
                handle.abort();
                Command::notify_shell(StopWalk { id }).into()
            }
            None => Command::done(),
        }
    }

    /// The history entry of what the tab shows, with its search and scope.
    fn history_entry(&self) -> Option<HistoryEntry> {
        let path = if self.trash {
            CurrentPath::Trash
        } else {
            CurrentPath::One(self.path.clone()?.into())
        };
        Some(HistoryEntry::new_scoped(
            path,
            self.search.clone(),
            self.scope.clone(),
        ))
    }

    /// Records the search in history, unless it is what was recorded last,
    /// and returns how it changed (before, after) for the undo history.
    #[must_use]
    pub(super) fn commit_search(&mut self) -> Option<(Option<Search>, Option<Search>)> {
        let unchanged = match (&self.committed, &self.search) {
            (None, None) => true,
            (Some(a), Some(b)) => a.same_query(b),
            (Some(search), None) | (None, Some(search)) => !search.has_query(),
        };
        let before = std::mem::replace(&mut self.committed, self.search.clone());
        if unchanged {
            return None;
        }
        if let Some(entry) = self.history_entry() {
            self.history.visit(entry);
        }
        Some((before, self.search.clone()))
    }

    /// Puts back a search from the undo history, as already recorded.
    pub(super) fn restore_search(&mut self, search: Option<Search>) {
        if search.is_none() {
            self.scope = None;
        }
        self.committed.clone_from(&search);
        self.set_search(search);
    }

    /// The search bar; `has_favorites` decides whether nothing found offers
    /// to search the favorites.
    pub(super) fn search_view(&self, has_favorites: bool) -> Option<SearchView> {
        let search = self.search.as_ref()?;
        let awaiting_query = self.scope.is_some() && !search.has_scope_query();
        // As egui's: nothing matched in this folder alone, so offer more.
        let nothing_here = !awaiting_query
            && search.has_scope_query()
            && self.walk.is_none()
            && !self.loading
            && self.order.is_empty()
            && search.depth <= 1;
        let folder_count = self
            .scope
            .as_ref()
            .map_or(1, |folders| u32::try_from(folders.len()).unwrap_or(u32::MAX));
        let scope_name = match &self.scope {
            None => "This folder".to_owned(),
            Some(_) if self.scope_is_favorites => format!("Favorites ({folder_count})"),
            Some(folders) if folders.len() == 1 => {
                Location::parse(&folders[0]).title()
            }
            Some(_) => format!("{folder_count} folders"),
        };
        let origin_title = self
            .path
            .as_deref()
            .map_or_else(String::new, |p| Location::parse(p).title());
        Some(SearchView {
            offer_subfolders: nothing_here,
            offer_favorites: nothing_here && has_favorites && self.scope.is_none(),
            text: search.value.clone(),
            chips: search
                .chips
                .iter()
                .map(|chip| ChipView {
                    token: query::chip_token(chip),
                    error: match chip.inner() {
                        Chip::Name { pattern, kind, .. } | Chip::Content { pattern, kind } => {
                            pattern_error(pattern, *kind)
                        }
                        _ => None,
                    },
                })
                .collect(),
            case_sensitive: search.case_sensitive,
            depth: u32::try_from(search.depth.max(1)).unwrap_or(u32::MAX),
            any: search.match_mode == MatchMode::Any,
            searching: self.walk.is_some(),
            filters_on: filter_groups()
                .into_iter()
                .flat_map(|group| group.choices)
                .filter(|choice| {
                    query::parse_filter(&choice.token).is_some_and(|chip| preset_on(search, &chip))
                })
                .map(|choice| choice.token)
                .collect(),
            scope: if self.scope.is_some() {
                SearchScope::Favorites
            } else {
                SearchScope::Folder
            },
            content_pending: search.content_pending(),
            skip_ignored: search.skip_ignored,
            invert: search.invert,
            scanned: if self.shows_matches() {
                u32::try_from(self.scanned).unwrap_or(u32::MAX)
            } else {
                0
            },
            awaiting_query,
            stopped: self.walk_stopped,
            unlimited: search.is_unlimited(),
            folder_count,
            scope_name,
            origin_title,
        })
    }

    /// What to highlight in shown names: the search's plain words.
    pub(super) fn highlights(&self) -> Option<Highlights> {
        self.filter.as_deref().and_then(Highlights::new)
    }
}

/// `name`'s bytes matching `highlights`.
pub(super) fn ranges(highlights: Option<&Highlights>, name: &str) -> Vec<TextRange> {
    highlights.map_or_else(Vec::new, |highlights| {
        highlights
            .ranges(name)
            .into_iter()
            .map(|range| TextRange {
                start: u32::try_from(range.start).unwrap_or(u32::MAX),
                end: u32::try_from(range.end).unwrap_or(u32::MAX),
            })
            .collect()
    })
}

/// `dir` as shown in the Folder column: below `root` when it is inside it.
pub(super) fn relative_dir(dir: &str, root: Option<&str>) -> String {
    let Some(root) = root else {
        return dir.to_owned();
    };
    // Compare with one separator style; Windows accepts both.
    let normalize = |path: &str| path.replace('\\', "/");
    let dir_norm = normalize(dir);
    let root_norm = normalize(root);
    let root_norm = root_norm.trim_end_matches('/');
    dir_norm.strip_prefix(root_norm).map_or_else(
        || dir.to_owned(),
        |rest| {
            rest.trim_start_matches('/')
                .replace('/', std::path::MAIN_SEPARATOR_STR)
        },
    )
}

/// Marks the ids of search watches apart from those of folder watches,
/// which are generations.
const SEARCH_WATCH: u64 = 1 << 62;

/// The folders a search's watch covers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct WatchedFolders {
    roots: Vec<String>,
    /// Subfolders too. Only one folder is watched this deep (as egui did):
    /// several deep watches would hold up the system's watcher, so in
    /// several folders only changes right inside them show at once.
    recursive: bool,
}

impl WatchedFolders {
    /// What watching `key` takes beyond the watch of the tab's `folder`;
    /// `None` when that watch is enough.
    fn of(key: &ReadKey, folder: Option<&str>) -> Option<Self> {
        if key.is_flat() || key.roots.is_empty() {
            return None;
        }
        let recursive = key.roots.len() == 1 && key.depth > 1;
        let only_folder = key.roots.len() == 1 && folder == key.roots.first().map(String::as_str);
        if only_folder && !recursive {
            return None;
        }
        Some(Self {
            roots: key.roots.clone(),
            recursive,
        })
    }
}

impl DirFleet {
    /// Reads what the tab shows: the Trash, a scan's results, its folder,
    /// or a walk through its search's folders. Results carry the tab's
    /// generation.
    pub(super) fn load(tab: &mut Tab, number: u32) -> Command<Effect, Event> {
        let stop = tab.stop_walk();
        let generation = tab.generation;
        // Only the read it was set for may be answered from a kept listing.
        let fresh = !std::mem::take(&mut tab.cached_read);
        if tab.trash {
            return stop.and(tab.stop_watching_search()).and(Self::list_trash(
                number,
                tab.list_view(),
                generation,
            ));
        }
        if tab.results.is_some() {
            return stop
                .and(tab.stop_watching_search())
                .and(Self::scan(tab, number));
        }
        tab.walk_stopped = false;
        let Some(key) = tab.read_key() else {
            // A scoped search with no query yet waits cleanly without walking.
            tab.read = None;
            tab.loading = false;
            tab.reading = false;
            tab.rewalk = false;
            tab.error = None;
            tab.listing = Arc::default();
            tab.order = Vec::new();
            tab.groups = Vec::new();
            tab.matched = Arc::default();
            tab.scanned = 0;
            return stop.and(tab.stop_watching_search()).and(render());
        };
        tab.read = Some(key.clone());
        let stop = stop.and(Self::watch_search(tab, number, &key));
        if !key.has_content() {
            tab.matched = Arc::default();
            tab.scanned = 0;
        }
        if key.is_flat() {
            let path = key.roots.into_iter().next().unwrap_or_default();
            tab.reading = true;
            return stop.and(Self::list(number, path, tab.list_view(), generation, fresh));
        }
        let walk = Command::stream_from_shell(SearchWalk {
            id: generation,
            roots: key.roots,
            depth: u32::try_from(key.depth).unwrap_or(crate::search::UNLIMITED_DEPTH_U32),
            view: tab.list_view(),
            content: key.content,
            skip_ignored: key.skip_ignored,
        })
        .then_send(move |update| Event::Walked {
            tab: number,
            generation,
            update,
        });
        tab.walk = Some((generation, walk.abort_handle()));
        stop.and(walk)
    }

    /// Watches the folders a search walks, so what it found follows what
    /// changes in them, when they are other than the tab's folder alone
    /// (its own watch covers that). A watch that already covers them is
    /// kept, so the walks its changes start don't start it again.
    fn watch_search(tab: &mut Tab, number: u32, key: &ReadKey) -> Command<Effect, Event> {
        let wanted = WatchedFolders::of(key, tab.path.as_deref());
        if tab.search_watch.as_ref().map(|(_, _, watched)| watched) == wanted.as_ref() {
            return Command::done();
        }
        let stop = tab.stop_watching_search();
        let Some(wanted) = wanted else {
            return stop;
        };
        // Its own ids: a folder watch takes the generation itself.
        let id = tab.generation | SEARCH_WATCH;
        let mut roots = wanted.roots.clone().into_iter();
        let watch = Command::stream_from_shell(Watch {
            id,
            path: roots.next().unwrap_or_default(),
            more: roots.collect(),
            recursive: wanted.recursive,
        })
        .then_send(move |event| Event::Watched {
            tab: number,
            generation: id,
            event,
        });
        tab.search_watch = Some((id, watch.abort_handle(), wanted));
        stop.and(watch)
    }

    /// A change in the folders the tab's search walks: walked again, once
    /// a walk under way has ended.
    pub(super) fn search_watched(
        tab: &mut Tab,
        number: u32,
        event: &WatchEvent,
    ) -> Command<Effect, Event> {
        match event {
            // The walk started with the watch; what it missed is little.
            WatchEvent::Ready => Command::done(),
            WatchEvent::Changed if tab.walk.is_some() => {
                tab.rewalk = true;
                Command::done()
            }
            WatchEvent::Changed => Command::event(Event::Refresh { tab: number }),
            // What was found stays, without live updates; the folder's own
            // watch says when those stop.
            WatchEvent::Failed(_) => {
                tab.search_watch = None;
                Command::done()
            }
        }
    }

    /// Reads the tab again with a new generation, dropping late results of
    /// the old read but keeping its rows until the new ones come.
    pub(super) fn reread(
        tab: &mut Tab,
        number: u32,
        generation: &mut u64,
    ) -> Command<Effect, Event> {
        *generation += 1;
        tab.generation = *generation;
        tab.loading = true;
        tab.error = None;
        Self::load(tab, number)
    }

    /// Shows the tab's listing for its new search or view: read again when
    /// what is read changed, ordered again otherwise.
    pub(super) fn refilter(
        tab: &mut Tab,
        number: u32,
        generation: &mut u64,
    ) -> Command<Effect, Event> {
        if !tab.trash && tab.read_key() != tab.read {
            return Self::reread(tab, number, generation);
        }
        // A listing still being read is ordered when it arrives.
        if tab.loading {
            return Command::done();
        }
        Self::reorder(tab, number)
    }

    /// Part or all of a walk's results.
    pub(super) fn walked(
        model: &mut Model,
        tab: u32,
        generation: u64,
        update: WalkUpdate,
    ) -> Command<Effect, Event> {
        if let Some(state) = Self::current(model, tab, generation) {
            state.walk_root = Some(update.root);
            state.matched = update.matched;
            state.scanned = update.scanned;
            if update.done {
                state.walk = None;
            }
        }
        let rewalk = update.done
            && Self::current(model, tab, generation)
                .is_some_and(|state| std::mem::take(&mut state.rewalk));
        let listed = Self::listed(model, tab, generation, update.output);
        if rewalk {
            return listed.and(Command::event(Event::Refresh { tab }));
        }
        listed
    }

    /// Whether [`Self::other_search_event`] handles the event.
    const fn is_other_search_event(event: &Event) -> bool {
        matches!(
            event,
            Event::SetScope { .. }
                | Event::SetSearchScope { .. }
                | Event::OpenSearch { .. }
                | Event::OpenDeepSearch { .. }
                | Event::EditSearchQuery { .. }
                | Event::ClearRecentSearches
                | Event::DeleteRecentSearch { .. }
                | Event::SetSearchDefaults { .. }
                | Event::Walked { .. }
        )
    }

    /// The search events of Rust shells and of walks, which don't edit the
    /// search as the search bar does.
    fn other_search_event(model: &mut Model, event: Event) -> Command<Effect, Event> {
        match event {
            Event::SetScope { tab, folders } => Self::set_scope(model, tab, folders),
            Event::SetSearchScope { tab, folders } => Self::set_search_scope(model, tab, folders),
            Event::OpenSearch { tab } => Self::open_search(model, tab),
            Event::OpenDeepSearch { tab } => Self::open_deep_search(model, tab),
            Event::EditSearchQuery {
                tab,
                text,
                chips,
                record,
            } => Self::edit_query(model, tab, text, chips.0, record),
            Event::ClearRecentSearches => {
                model.recent_searches.clear();
                render()
            }
            Event::DeleteRecentSearch { index } => {
                let idx = index as usize;
                if idx < model.recent_searches.len() {
                    model.recent_searches.remove(idx);
                    return render();
                }
                Command::done()
            }
            Event::SetSearchDefaults {
                depth,
                favorites_depth,
                skip_ignored,
                case_sensitive,
            } => {
                model.settings.search_default_depth = depth.max(1);
                model.settings.search_favorites_depth = favorites_depth.max(1);
                if depth > 1 {
                    model.settings.search_last_deep_depth = depth;
                }
                model.settings.search_default_skip_ignored = skip_ignored;
                model.settings.search_default_case_sensitive = case_sensitive;
                render()
            }
            Event::Walked {
                tab,
                generation,
                update,
            } => Self::walked(model, tab, generation, update),
            _ => Command::done(),
        }
    }

    /// The events that change a tab's search.
    #[allow(clippy::too_many_lines)]
    pub(super) fn search_event(model: &mut Model, event: Event) -> Command<Effect, Event> {
        if Self::is_other_search_event(&event) {
            return Self::other_search_event(model, event);
        }
        let Some(tab) = search_tab(&event) else {
            return Command::done();
        };
        let Model {
            tabs,
            generation,
            sidebar,
            files,
            settings,
            recent_searches,
            ..
        } = model;
        let Some(id) = tab_id(tab) else {
            return Command::done();
        };
        let Some(state) = tabs.get_mut(&id) else {
            return Command::done();
        };
        // Typing still waiting for its pause becomes its own step first, so
        // Undo takes back the later edit alone.
        if !matches!(
            event,
            Event::SetSearchText { .. }
                | Event::SearchPaused { .. }
                | Event::StopSearch { .. }
                | Event::ResumeSearch { .. }
        ) {
            Self::record_search(files, id, state.commit_search());
        }
        let mut search = state.search.clone().unwrap_or_default();
        let mut typing = Command::done();
        // Escape clears the text, then the filters, then closes, as egui's.
        let closed = match &event {
            Event::CloseSearch { .. } => true,
            Event::SearchEscape { .. } => search.value.is_empty() && search.chips.is_empty(),
            _ => false,
        };
        let typed_text = matches!(event, Event::SetSearchText { .. });
        match event {
            Event::SetSearchText { text, .. } => {
                if text == search.value && state.search.is_some() {
                    return Command::done();
                }
                search.value = text;
                state.typed += 1;
                let typed = state.typed;
                typing = Command::request_from_shell(Delay {
                    millis: TYPING_COMMIT_MILLIS,
                })
                .then_send(move |()| Event::SearchPaused { tab, typed });
            }
            Event::CommitSearchText { .. } => {
                search.commit_text();
            }
            Event::SearchEscape { .. } if !search.value.is_empty() => search.value.clear(),
            Event::SearchEscape { .. } => search.chips.clear(),
            Event::ToggleSearchFilter { token, .. } => {
                if !toggle_filter(&mut search, &token) {
                    return Command::done();
                }
            }
            Event::RemoveSearchChip { index, .. } => {
                if (index as usize) < search.chips.len() {
                    search.chips.remove(index as usize);
                }
            }
            Event::SetSearchCase { on, .. } => search.case_sensitive = on,
            Event::SetSearchIgnored { on, .. } => search.skip_ignored = on,
            Event::SetSearchInvert { on, .. } => search.invert = on,
            Event::SetSearchDepth { depth, .. } => {
                let d = depth.max(1);
                search.depth = d as usize;
                if d > 1 {
                    settings.search_last_deep_depth = d;
                }
                if state.scope.is_none() {
                    state.folder_depth = Some(d as usize);
                }
            }
            Event::SetSearchAny { any, .. } => {
                search.match_mode = if any { MatchMode::Any } else { MatchMode::All };
            }
            Event::StopSearch { .. } => {
                state.loading = false;
                state.rewalk = false;
                state.walk_stopped = true;
                return state.stop_walk().and(render());
            }
            Event::ResumeSearch { .. } => {
                state.walk_stopped = false;
                return render().and(Self::reread(state, tab, generation));
            }
            Event::SetSearchFavorites { on, .. } => {
                let favorites: Vec<String> =
                    sidebar.favorites.iter().map(|f| f.path.clone()).collect();
                if on && !favorites.is_empty() {
                    if state.scope.is_none() {
                        state.folder_depth = Some(search.depth.max(1));
                        if search.depth <= 1 {
                            search.depth = settings.search_favorites_depth.max(1) as usize;
                        }
                    }
                    state.scope = Some(favorites);
                    state.scope_is_favorites = true;
                } else {
                    if state.scope.is_some() {
                        search.depth = state
                            .folder_depth
                            .take()
                            .unwrap_or_else(|| settings.search_default_depth.max(1) as usize);
                    }
                    state.scope = None;
                    state.scope_is_favorites = false;
                }
            }
            Event::SearchPaused { typed, .. } => {
                // Typing went on: a later pause records it.
                if typed == state.typed
                    && let Some(change) = state.commit_search()
                {
                    Self::record_recent_search(recent_searches, state);
                    Self::record_search(files, id, Some(change));
                }
                return render();
            }
            _ => {}
        }
        if closed {
            state.scope = None;
            state.scope_is_favorites = false;
            state.folder_depth = None;
            state.walk_stopped = false;
        }
        state.set_search((!closed).then_some(search));
        if !typed_text
            && let Some(change) = state.commit_search()
        {
            Self::record_recent_search(recent_searches, state);
            Self::record_search(files, id, Some(change));
        }
        render()
            .and(Self::refilter(state, tab, generation))
            .and(typing)
    }
}

impl DirFleet {
    /// Records the tab's committed query in `recent_searches`.
    pub(super) fn record_recent_search(
        recent: &mut Vec<super::ops::PersistedRecentSearch>,
        state: &Tab,
    ) {
        let Some(search) = state.search.as_ref().filter(|s| s.has_scope_query()) else {
            return;
        };
        let text = query::format(search);
        let text = text.trim().to_owned();
        if text.is_empty() {
            return;
        }
        let entry = super::ops::PersistedRecentSearch {
            query: text,
            favorites: state.scope_is_favorites,
            depth: u32::try_from(search.depth.max(1)).unwrap_or(crate::search::UNLIMITED_DEPTH_U32),
        };
        recent.retain(|item| item.query != entry.query || item.favorites != entry.favorites);
        recent.insert(0, entry);
        recent.truncate(MAX_RECENT_SEARCHES);
    }

    /// Opens the tab's search, empty, with persistent defaults or its last options.
    fn open_search(model: &mut Model, tab: u32) -> Command<Effect, Event> {
        let default_search = Search {
            depth: model.settings.search_default_depth.max(1) as usize,
            skip_ignored: model.settings.search_default_skip_ignored,
            case_sensitive: model.settings.search_default_case_sensitive,
            ..Search::default()
        };
        let Some(state) = tab_id(tab).and_then(|id| model.tabs.get_mut(&id)) else {
            return Command::done();
        };
        if state.search.is_some() {
            return Command::done();
        }
        let search = state.closed_search.clone().unwrap_or(default_search);
        state.set_search(Some(search));
        // Opening is no step of its own: what follows is undone to an open,
        // empty search.
        let _ = state.commit_search();
        render().and(Self::refilter(state, tab, &mut model.generation))
    }

    /// Opens the tab's search with subfolders enabled (`Ctrl+Shift+F`).
    fn open_deep_search(model: &mut Model, tab: u32) -> Command<Effect, Event> {
        let deep_depth = model.settings.search_last_deep_depth.max(2) as usize;
        let fav_depth = model.settings.search_favorites_depth.max(2) as usize;
        let default_search = Search {
            depth: deep_depth,
            skip_ignored: model.settings.search_default_skip_ignored,
            case_sensitive: model.settings.search_default_case_sensitive,
            ..Search::default()
        };
        let Some(state) = tab_id(tab).and_then(|id| model.tabs.get_mut(&id)) else {
            return Command::done();
        };
        let mut search = state
            .search
            .clone()
            .or_else(|| state.closed_search.clone())
            .unwrap_or(default_search);
        if search.depth <= 1 {
            search.depth = if state.scope.is_some() {
                fav_depth
            } else {
                deep_depth
            };
        }
        state.set_search(Some(search));
        let _ = state.commit_search();
        render().and(Self::refilter(state, tab, &mut model.generation))
    }

    /// The text and chips a Rust shell's chip editor left: recorded now when
    /// `record`, new text after a pause, chips being edited never.
    fn edit_query(
        model: &mut Model,
        tab: u32,
        text: String,
        chips: Vec<Chip>,
        record: bool,
    ) -> Command<Effect, Event> {
        let Model {
            tabs,
            generation,
            files,
            recent_searches,
            ..
        } = model;
        let Some((id, state)) = tab_id(tab).and_then(|id| Some((id, tabs.get_mut(&id)?))) else {
            return Command::done();
        };
        let mut search = state.search.clone().unwrap_or_default();
        let typed = search.value != text;
        let changed = typed || search.chips != chips || state.search.is_none();
        if !changed && !record {
            return Command::done();
        }
        search.value = text;
        search.chips = chips;
        state.set_search(Some(search));
        let mut typing = Command::done();
        if record {
            if let Some(change) = state.commit_search() {
                Self::record_recent_search(recent_searches, state);
                Self::record_search(files, id, Some(change));
            }
        } else if typed {
            state.typed += 1;
            let typed = state.typed;
            typing = Command::request_from_shell(Delay {
                millis: TYPING_COMMIT_MILLIS,
            })
            .then_send(move |()| Event::SearchPaused { tab, typed });
        }
        render()
            .and(Self::refilter(state, tab, generation))
            .and(typing)
    }

    /// Changes the tab's search scope to custom `folders` (or empty to return
    /// to the tab's own folder), automatically applying the user's multi-folder
    /// depth when entering scope.
    fn set_search_scope(
        model: &mut Model,
        tab: u32,
        folders: Vec<String>,
    ) -> Command<Effect, Event> {
        let Model {
            tabs,
            generation,
            settings,
            ..
        } = model;
        let Some(state) = tab_id(tab).and_then(|id| tabs.get_mut(&id)) else {
            return Command::done();
        };
        let mut search = state.search.clone().unwrap_or_default();
        if folders.is_empty() {
            if state.scope.is_some() {
                search.depth = state
                    .folder_depth
                    .take()
                    .unwrap_or_else(|| settings.search_default_depth.max(1) as usize);
            }
            state.scope = None;
        } else {
            if state.scope.is_none() {
                state.folder_depth = Some(search.depth.max(1));
                if search.depth <= 1 {
                    search.depth = settings.search_favorites_depth.max(1) as usize;
                }
            }
            state.scope = Some(folders);
        }
        state.scope_is_favorites = false;
        state.set_search(Some(search));
        render().and(Self::refilter(state, tab, generation))
    }

    /// The folders a Rust shell shows in the tab instead of its own.
    fn set_scope(model: &mut Model, tab: u32, folders: Vec<String>) -> Command<Effect, Event> {
        let Some(state) = tab_id(tab).and_then(|id| model.tabs.get_mut(&id)) else {
            return Command::done();
        };
        let scope = (!folders.is_empty()).then_some(folders);
        if state.scope == scope {
            return Command::done();
        }
        state.scope = scope;
        state.scope_is_favorites = false;
        render().and(Self::refilter(state, tab, &mut model.generation))
    }
}

/// A search's chips, as a Rust shell's chip editor left them. Opaque to
/// facet: it never leaves Rust.
#[derive(Clone, Debug, PartialEq, Eq, Default, facet::Facet)]
#[facet(opaque)]
pub struct SharedChips(pub Vec<Chip>);

/// A tab's whole search, or none, for a shell in Rust
/// (`TabViewModel::query`). Opaque to facet: it never leaves Rust.
#[derive(Clone, Debug, PartialEq, Eq, Default, facet::Facet)]
#[facet(opaque)]
pub struct SharedSearch(pub Option<Search>);

/// Turns the filter `token` on or off in `search`, as the "+ Filter" menu
/// does; `false` when the token isn't a filter.
fn toggle_filter(search: &mut Search, token: &str) -> bool {
    let Some(chip) = query::parse_filter(token) else {
        return false;
    };
    match chip {
        Chip::Kind(kinds) if kinds.len() == 1 => {
            search.toggle_kind(kinds[0]);
        }
        chip if search.chips.contains(&chip) => search.chips.retain(|old| *old != chip),
        chip => {
            search.add_chip(chip);
        }
    }
    true
}

/// The tab a search event is for.
const fn search_tab(event: &Event) -> Option<u32> {
    match event {
        Event::SetSearchText { tab, .. }
        | Event::CommitSearchText { tab }
        | Event::ToggleSearchFilter { tab, .. }
        | Event::RemoveSearchChip { tab, .. }
        | Event::SetSearchCase { tab, .. }
        | Event::SetSearchIgnored { tab, .. }
        | Event::SetSearchInvert { tab, .. }
        | Event::SetSearchDepth { tab, .. }
        | Event::SetSearchAny { tab, .. }
        | Event::CloseSearch { tab }
        | Event::StopSearch { tab }
        | Event::ResumeSearch { tab }
        | Event::SetSearchFavorites { tab, .. }
        | Event::SetSearchScope { tab, .. }
        | Event::SearchPaused { tab, .. }
        | Event::SearchEscape { tab }
        | Event::OpenSearch { tab }
        | Event::OpenDeepSearch { tab }
        | Event::EditSearchQuery { tab, .. } => Some(*tab),
        _ => None,
    }
}
