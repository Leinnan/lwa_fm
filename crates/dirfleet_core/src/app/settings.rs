//! The settings the core acts on, kept between launches, as egui's: the
//! terminal, theme, icon size, asking before the Trash, what the sidebar
//! shows, whether selected previews play, and the view new folders get.
use crux_core::Command;
use crux_core::render::render;
use facet::Facet;
use serde::{Deserialize, Serialize};

use super::{DirFleet, Effect, Event, FolderView, Model};

#[derive(Facet, Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[repr(C)]
pub enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Facet, Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[repr(C)]
pub enum IconSize {
    Small,
    #[default]
    Medium,
    Large,
    ExtraLarge,
}

impl IconSize {
    pub const ALL: [Self; 4] = [Self::Small, Self::Medium, Self::Large, Self::ExtraLarge];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Small => "Small",
            Self::Medium => "Medium",
            Self::Large => "Large",
            Self::ExtraLarge => "Extra large",
        }
    }

    /// The grid's icon edge, in points.
    pub const fn points(self) -> u32 {
        match self {
            Self::Small => 40,
            Self::Medium => 56,
            Self::Large => 80,
            Self::ExtraLarge => 112,
        }
    }
}

/// How many copies, moves and deletions run at a time; the rest wait.
#[derive(Facet, Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[repr(C)]
pub enum QueueMode {
    /// One on each drive: two that share a drive take turns, two on
    /// different drives run together.
    #[default]
    PerVolume,
    OneAtATime,
    /// Each starts at once.
    Unlimited,
}

impl QueueMode {
    pub const ALL: [Self; 3] = [Self::PerVolume, Self::OneAtATime, Self::Unlimited];

    pub const fn label(self) -> &'static str {
        match self {
            Self::PerVolume => "One per drive",
            Self::OneAtATime => "One at a time",
            Self::Unlimited => "All at once",
        }
    }
}

#[derive(Facet, Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(default)]
#[allow(clippy::struct_excessive_bools)]
pub struct Settings {
    /// The terminal app Open in Terminal starts: a name on macOS
    /// ("Terminal", "iTerm"), a program elsewhere.
    pub terminal: String,
    pub appearance: Appearance,
    pub icon_size: IconSize,
    /// Ask before moving items to the Trash.
    pub confirm_trash: bool,
    /// Ask whether to move or copy items dropped on a folder.
    pub confirm_drop: bool,
    pub show_recent: bool,
    pub show_trash: bool,
    /// List the tags in the sidebar.
    pub show_tags: bool,
    /// Show how full each drive is under its sidebar row.
    pub show_drive_capacity: bool,
    /// Say when a drive is connected or disconnected.
    pub notify_drive_changes: bool,
    /// Count the files opened from the app, for "Date opened" and "Opens".
    pub track_open_history: bool,
    /// Play the selected grid tile's video or GIF, not only the hovered one.
    pub animate_selected_previews: bool,
    /// Suggest Full Disk Access at launch while it is off (macOS).
    pub ask_full_disk_access: bool,
    /// How copies, moves and deletions take turns.
    pub queue_mode: QueueMode,
    /// Read each copied file back and compare it with its original.
    pub verify_copies: bool,
    /// Open archives (zip, 7z, rar, tar…) as folders rather than in their
    /// app.
    pub browse_archives: bool,
    /// Add up the folders in view, for the Size column. Off by default:
    /// every folder shown is read through to its last file.
    pub folder_sizes: bool,
    /// Default subfolder depth for new single-folder searches (`1` = flat,
    /// `2..` = levels including root, `UNLIMITED_DEPTH_U32` = unlimited).
    pub search_default_depth: u32,
    /// Default subfolder depth when switching to Favorites or custom folders.
    pub search_favorites_depth: u32,
    /// Last deep-search depth chosen by the user, restored when toggling
    /// "Include subfolders" on or pressing `Ctrl+Shift+F`.
    pub search_last_deep_depth: u32,
    /// Default `.gitignore` skip behavior for deep searches.
    pub search_default_skip_ignored: bool,
    /// Default case-sensitivity for new searches.
    pub search_default_case_sensitive: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            terminal: if cfg!(target_os = "macos") {
                "Terminal".into()
            } else if cfg!(windows) {
                "cmd".into()
            } else {
                "x-terminal-emulator".into()
            },
            appearance: Appearance::System,
            icon_size: IconSize::Medium,
            confirm_trash: false,
            confirm_drop: false,
            show_recent: true,
            show_trash: true,
            show_tags: true,
            show_drive_capacity: true,
            notify_drive_changes: true,
            track_open_history: true,
            animate_selected_previews: false,
            ask_full_disk_access: true,
            queue_mode: QueueMode::PerVolume,
            verify_copies: false,
            browse_archives: true,
            folder_sizes: false,
            search_default_depth: 1,
            search_favorites_depth: crate::search::UNLIMITED_DEPTH_U32,
            search_last_deep_depth: 4,
            search_default_skip_ignored: false,
            search_default_case_sensitive: false,
        }
    }
}

/// An icon size and its label, for menus.
#[derive(Facet, Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct IconSizeChoice {
    pub size: IconSize,
    pub label: String,
}

pub(super) fn icon_size_choices() -> Vec<IconSizeChoice> {
    IconSize::ALL
        .into_iter()
        .map(|size| IconSizeChoice {
            size,
            label: size.label().to_owned(),
        })
        .collect()
}

impl DirFleet {
    /// The events that change settings.
    pub(super) fn settings_event(model: &mut Model, event: Event) -> Command<Effect, Event> {
        match event {
            Event::ChangeSettings { settings } => {
                let terminal_changed = settings.terminal != model.settings.terminal;
                model.settings = settings;
                // A looser queue lets waiting operations start.
                let started = Self::pump(model);
                if terminal_changed {
                    return render().and(started).and(Self::check_terminal(model));
                }
                render().and(started)
            }
            Event::RestoreDefaultSettings => {
                model.settings = Settings::default();
                model.default_view = FolderView::default();
                let shown = Self::follow_folder_defaults(model);
                render().and(Self::pump(model)).and(shown)
            }
            Event::SetFolderDefaults { view } => {
                model.default_view = view;
                render().and(Self::follow_folder_defaults(model))
            }
            _ => Command::done(),
        }
    }

    /// Shows the folder defaults in the tabs of folders without a view of
    /// their own.
    fn follow_folder_defaults(model: &mut Model) -> Command<Effect, Event> {
        let keys: std::collections::BTreeSet<String> = model
            .tabs
            .values()
            .filter_map(super::Tab::view_key)
            .filter(|key| !model.folder_views.contains_key(key))
            .collect();
        let shown: Vec<_> = keys
            .iter()
            .map(|key| Self::follow_folder_view(model, key))
            .collect();
        Command::all(shown)
    }
}
