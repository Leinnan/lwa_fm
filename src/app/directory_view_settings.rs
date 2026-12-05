use serde::{Deserialize, Serialize};

#[derive(Deserialize, Serialize, Debug, Clone)]
#[serde(default)] // if we add new fields, give them default values when deserializing old state
#[derive(Default)]
pub struct DirectoryViewSettings {
    pub sorting: super::Sort,
    pub display_type: super::DisplayType,
    pub invert_sort: bool,
}

impl DirectoryViewSettings {
    pub fn change_sort(&mut self, new_sort: super::Sort) {
        if self.sorting == new_sort {
            self.invert_sort = !self.invert_sort;
        } else {
            self.sorting = new_sort;
        }
    }
}

#[derive(Deserialize, Serialize, Debug, Clone)]
#[serde(default)] // if we add new fields, give them default values when deserializing old state
#[derive(Default)]
pub struct DirectoryShowHidden(pub bool);

impl From<dirfleet_core::app::FolderView> for DirectoryViewSettings {
    fn from(view: dirfleet_core::app::FolderView) -> Self {
        Self {
            sorting: view.sort,
            display_type: view.display,
            invert_sort: view.invert,
        }
    }
}

impl DirectoryViewSettings {
    /// `base` sorted and shown as these say.
    pub const fn applied_to(
        &self,
        base: dirfleet_core::app::FolderView,
    ) -> dirfleet_core::app::FolderView {
        dirfleet_core::app::FolderView {
            sort: self.sorting,
            invert: self.invert_sort,
            display: self.display_type,
            ..base
        }
    }
}

/// Asks the core to show `tab`'s folder as `view` and keep that for the
/// folder, then has egui follow (as the next queued actions).
pub fn change_folder_view(
    ctx: &egui::Context,
    tab: &crate::app::dock::TabData,
    view: dirfleet_core::app::FolderView,
) {
    use crate::app::commands::ActionToPerform;
    let events = crate::app::dock::folder_view_events(tab.id, tab.folder_view, view);
    if events.is_empty() {
        return;
    }
    for event in events {
        ActionToPerform::CoreEvent(Box::new(event)).schedule(ctx);
    }
    ActionToPerform::ViewSettingsChanged(crate::app::DataSource::Local).schedule(ctx);
}
