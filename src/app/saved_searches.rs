//! Saved searches in the UI: the sidebar section, the save / edit dialog,
//! running, updating and reverting. Every change to the list is undoable.

use super::commands::{ActionToPerform, ModalWindow};
use super::search::{MatchMode, SavedScope, SavedSearch, SavedSearches, Search, query};
use super::{App, ui};
use crate::app::dock::TabId;
use crate::locations::Locations;
use crate::widgets::chip_input::{ChipContext, chip_input};
use egui::{Context, Ui};
use lucide_icons::Icon;
use std::path::PathBuf;

/// Where to run a saved search.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunTarget {
    ActiveTab,
    Tab(TabId),
    NewTab,
}

/// Drag payload for reordering saved searches in the sidebar.
#[derive(Debug, Clone, Copy)]
struct DraggedSavedSearch(u64);

/// State of the save / edit dialog.
#[derive(Debug, Clone)]
pub struct SavedSearchEditor {
    /// `None` saves a new search.
    id: Option<u64>,
    name: String,
    query: Search,
    scope: SavedScope,
    new_folder: String,
    /// Run the search in the active tab after saving a new one.
    attach_to_tab: Option<TabId>,
    focused: bool,
}

/// The saved searches, as the core keeps them.
pub fn saved_list(tabs: &crate::app::dock::Workspace) -> SavedSearches {
    SavedSearches {
        searches: tabs
            .core_view()
            .saved_list
            .iter()
            .map(|saved| saved.0.clone())
            .collect(),
    }
}

impl App {
    /// Runs a saved search in a tab: the core opens its folders with its
    /// query, and egui follows.
    pub(crate) fn run_saved_search(&mut self, ctx: &Context, id: u64, target: RunTarget) {
        let Some(saved) = saved_list(&self.tabs).get(id).cloned() else {
            self.toast(
                dirfleet_core::app::ToastKind::Info,
                "That saved search no longer exists.".to_owned(),
            );
            return;
        };
        let tab_id = match target {
            RunTarget::ActiveTab => self.tabs.get_current_tab().map(|tab| tab.id),
            RunTarget::Tab(id) => Some(id),
            RunTarget::NewTab => {
                let start = match &saved.scope {
                    SavedScope::Folders(paths) => paths.first().cloned(),
                    _ => None,
                }
                .or_else(|| self.tabs.get_current_path());
                if let Some(path) = start
                    && let Some(new_id) = self.tabs.open_in_new_tab(&path)
                {
                    // Runs after the new tab has opened its folder.
                    ActionToPerform::RunSavedSearch {
                        id,
                        target: RunTarget::Tab(new_id),
                    }
                    .schedule(ctx);
                }
                return;
            }
        };
        let Some(tab_id) = tab_id else {
            return;
        };
        self.tabs
            .send_to_core(dirfleet_core::app::Event::RunSavedSearch {
                tab: tab_id.number(),
                id,
            });
        self.follow_core(ctx);
    }

    /// Opens the dialog that saves the active tab's search.
    pub(crate) fn open_save_dialog(&mut self, _ctx: &Context) {
        let saved = saved_list(&self.tabs);
        let Some((tab_id, search, is_favorites_scope)) = self.tabs.get_current_tab().map(|tab| {
            (
                tab.id,
                tab.search.clone(),
                tab.search_view
                    .as_ref()
                    .is_some_and(|sv| sv.scope == dirfleet_core::app::SearchScope::Favorites),
            )
        }) else {
            return;
        };
        let Some(search) = search else {
            self.toast(
                dirfleet_core::app::ToastKind::Info,
                "Start a search to save it.".to_owned(),
            );
            return;
        };
        let scope = if is_favorites_scope {
            let core_scope = self
                .tabs
                .shown_in_core(tab_id)
                .map(|ct| ct.scope.clone())
                .unwrap_or_default();
            let favs: Vec<String> = self
                .tabs
                .core_view()
                .favorites
                .iter()
                .map(|f| f.path.clone())
                .collect();
            if !favs.is_empty() && core_scope == favs {
                SavedScope::Favorites
            } else if !core_scope.is_empty() {
                SavedScope::Folders(core_scope.iter().map(PathBuf::from).collect())
            } else {
                SavedScope::Favorites
            }
        } else {
            SavedScope::CurrentFolder
        };
        let text = query::format(&search);
        let name = saved.free_name(&text.chars().take(40).collect::<String>());
        self.saved_editor = Some(SavedSearchEditor {
            id: None,
            name,
            query: Search {
                saved_from: None,
                ..search
            },
            scope,
            new_folder: String::new(),
            attach_to_tab: Some(tab_id),
            focused: false,
        });
        self.display_modal = Some(ModalWindow::EditSavedSearch);
    }

    pub(crate) fn open_edit_dialog(&mut self, _ctx: &Context, id: u64) {
        let Some(saved) = saved_list(&self.tabs).get(id).cloned() else {
            return;
        };
        self.saved_editor = Some(SavedSearchEditor {
            id: Some(id),
            name: saved.name,
            query: saved.query,
            scope: saved.scope,
            new_folder: String::new(),
            attach_to_tab: None,
            focused: false,
        });
        self.display_modal = Some(ModalWindow::EditSavedSearch);
    }

    /// Writes the active tab's search over the saved search it came from.
    pub(crate) fn update_saved_from_tab(&mut self, _ctx: &Context) {
        let saved = saved_list(&self.tabs);
        let Some(tab) = self.tabs.get_current_tab() else {
            return;
        };
        let Some(id) = tab.search.as_ref().and_then(|search| search.saved_from) else {
            return;
        };
        let tab = tab.id.number();
        let name = saved.get(id).map(|s| s.name.clone()).unwrap_or_default();
        self.tabs
            .send_to_core(dirfleet_core::app::Event::UpdateSavedSearch { tab });
        self.toast(
            dirfleet_core::app::ToastKind::Success,
            format!("Updated \"{name}\" · Ctrl+Z to undo"),
        );
    }

    /// Puts the saved version back into the active tab's search.
    pub(crate) fn revert_to_saved(&mut self, ctx: &Context) {
        let Some(tab) = self.tabs.get_current_tab() else {
            return;
        };
        let tab = tab.id.number();
        self.tabs
            .send_to_core(dirfleet_core::app::Event::RevertSearch { tab });
        self.follow_core(ctx);
    }

    pub(crate) fn delete_saved_search(&mut self, _ctx: &Context, id: u64) {
        let name = saved_list(&self.tabs)
            .get(id)
            .map(|s| s.name.clone())
            .unwrap_or_default();
        self.tabs
            .send_to_core(dirfleet_core::app::Event::DeleteSavedSearch { id });
        self.toast(
            dirfleet_core::app::ToastKind::Info,
            format!("Deleted \"{name}\" · Ctrl+Z to undo"),
        );
    }

    pub(crate) fn duplicate_saved_search(&mut self, _ctx: &Context, id: u64) {
        self.tabs
            .send_to_core(dirfleet_core::app::Event::DuplicateSavedSearch { id });
    }

    /// Moves a saved search to `to` (an index in the list).
    pub(crate) fn move_saved_search(&mut self, _ctx: &Context, id: u64, to: usize) {
        let list = saved_list(&self.tabs).searches;
        let Some(from) = list.iter().position(|s| s.id == id) else {
            return;
        };
        let to = to.min(list.len().saturating_sub(1));
        self.tabs
            .send_to_core(dirfleet_core::app::Event::MoveSavedSearch {
                from: u32::try_from(from).unwrap_or(u32::MAX),
                to: u32::try_from(to).unwrap_or(u32::MAX),
            });
    }

    /// The rows of the "Saved searches" section of the sidebar.
    pub(crate) fn saved_searches_sidebar(
        ui: &mut Ui,
        saved: &SavedSearches,
        active_saved: Option<u64>,
    ) {
        let count = saved.searches.len();
        for (index, item) in saved.searches.iter().enumerate() {
            let response = ui::nav_row(
                ui,
                Icon::Search,
                &item.name,
                active_saved == Some(item.id),
                egui::Sense::click_and_drag(),
            );
            let response = response.on_hover_text(item.summary());
            let new_tab = response.middle_clicked()
                || (response.clicked() && ui.input(|i| i.modifiers.command));
            if new_tab || response.clicked() {
                ActionToPerform::RunSavedSearch {
                    id: item.id,
                    target: if new_tab {
                        RunTarget::NewTab
                    } else {
                        RunTarget::ActiveTab
                    },
                }
                .schedule(ui.ctx());
            }
            // Drag a row onto another to reorder.
            response.dnd_set_drag_payload(DraggedSavedSearch(item.id));
            if let Some(dragged) = response.dnd_hover_payload::<DraggedSavedSearch>()
                && dragged.0 != item.id
            {
                let y = response.rect.top();
                ui.painter().hline(
                    response.rect.x_range(),
                    y,
                    egui::Stroke::new(2.0, ui::Palette::of(ui).accent),
                );
            }
            if let Some(dragged) = response.dnd_release_payload::<DraggedSavedSearch>() {
                ActionToPerform::MoveSavedSearch {
                    id: dragged.0,
                    to: index,
                }
                .schedule(ui.ctx());
            }
            response.context_menu(|ui| saved_search_menu(ui, item, index, count));
        }
    }

    /// Draws the dialog for `ModalWindow::EditSavedSearch`.
    #[allow(clippy::too_many_lines)]
    pub(crate) fn saved_search_editor_ui(&mut self, ctx: &Context) {
        let Some(editor) = &mut self.saved_editor else {
            ActionToPerform::CloseActiveModalWindow.schedule(ctx);
            return;
        };
        let mut save = false;
        let mut run = false;
        let mut cancel = false;
        let has_favorites = !Locations::favorites(ctx).locations.is_empty();
        let name_taken = saved_list(&self.tabs)
            .searches
            .iter()
            .any(|s| s.name == editor.name.trim() && Some(s.id) != editor.id);
        let modal =
            egui::Modal::new(egui::Id::unique(ModalWindow::EditSavedSearch)).show(ctx, |ui| {
                ui.set_width((ctx.content_rect().width() - 64.0).clamp(320.0, 560.0));
                ui.heading(if editor.id.is_some() {
                    "Edit saved search"
                } else {
                    "Save search"
                });
                let label = ui.label("Name");
                let name = ui
                    .add(ui::text_field(ui, &mut editor.name).desired_width(ui.available_width()))
                    .labelled_by(label.id);
                if !editor.focused {
                    editor.focused = true;
                    name.request_focus();
                }
                if name_taken {
                    ui.colored_label(
                        ui.visuals().error_fg_color,
                        "Another saved search has this name.",
                    );
                }

                ui.add_space(6.0);
                ui.label("Find items matching");
                chip_input(
                    ui,
                    egui::Id::unique("saved_search_editor_query"),
                    &mut editor.query,
                    "Type words or filters like ext:pdf",
                    &ChipContext::default(),
                );
                ui.horizontal(|ui| {
                    let names = editor.query.chips.iter().filter(|c| c.is_name()).count()
                        + usize::from(!editor.query.value.trim().is_empty());
                    if names > 1 {
                        ui.selectable_value(
                            &mut editor.query.match_mode,
                            MatchMode::All,
                            "Match all",
                        );
                        ui.selectable_value(
                            &mut editor.query.match_mode,
                            MatchMode::Any,
                            "Match any",
                        );
                        ui.separator();
                    }
                    ui.checkbox(&mut editor.query.case_sensitive, "Match case");
                    ui.checkbox(&mut editor.query.invert, "Invert filter");
                    let mut deep = editor.query.depth > 1;
                    if ui.checkbox(&mut deep, "Include subfolders").changed() {
                        let last = self
                            .tabs
                            .core_view()
                            .settings
                            .search_last_deep_depth
                            .max(2) as usize;
                        editor.query.depth = if deep { last } else { 1 };
                    }
                    if deep {
                        let selected = super::search::depth_label(editor.query.depth);
                        egui::ComboBox::from_id_salt("saved_search_depth")
                            .selected_text(selected)
                            .show_ui(ui, |ui| {
                                for depth in [2, 3, 4, 6, 10, super::search::UNLIMITED_DEPTH] {
                                    ui.selectable_value(
                                        &mut editor.query.depth,
                                        depth,
                                        super::search::depth_label(depth),
                                    );
                                }
                            });
                        ui.checkbox(&mut editor.query.skip_ignored, "Skip .gitignore");
                    }
                });

                ui.add_space(6.0);
                ui.label("Search in");
                ui.horizontal(|ui| {
                    if ui
                        .selectable_label(
                            editor.scope == SavedScope::CurrentFolder,
                            "The open folder",
                        )
                        .on_hover_text("Runs in whatever folder the tab shows")
                        .clicked()
                    {
                        editor.scope = SavedScope::CurrentFolder;
                    }
                    ui.add_enabled_ui(has_favorites, |ui| {
                        if ui
                            .selectable_label(editor.scope == SavedScope::Favorites, "Favorites")
                            .clicked()
                        {
                            editor.scope = SavedScope::Favorites;
                        }
                    });
                    if ui
                        .selectable_label(
                            matches!(editor.scope, SavedScope::Folders(_)),
                            "These folders",
                        )
                        .clicked()
                        && !matches!(editor.scope, SavedScope::Folders(_))
                    {
                        editor.scope = SavedScope::Folders(Vec::new());
                    }
                });
                if let SavedScope::Folders(folders) = &mut editor.scope {
                    let mut remove = None;
                    for (index, folder) in folders.iter().enumerate() {
                        ui.horizontal(|ui| {
                            if ui::icon_button(ui, Icon::X, "Remove folder", false).clicked() {
                                remove = Some(index);
                            }
                            ui.add(egui::Label::new(folder.display().to_string()).truncate());
                        });
                    }
                    if let Some(index) = remove {
                        folders.remove(index);
                    }
                    ui.horizontal(|ui| {
                        let input = ui
                            .add(
                                ui::text_field(ui, &mut editor.new_folder)
                                    .hint_text("Folder path")
                                    .desired_width((ui.available_width() - 110.0).max(120.0)),
                            )
                            .accessible_name("Folder path");
                        #[cfg(any(windows, target_os = "macos"))]
                        if ui.button("Browse…").clicked() {
                            if let Some(folder) = crate::shell::pick_folder(None)
                                && !folders.contains(&folder)
                            {
                                folders.push(folder);
                            }
                        }
                        let path = PathBuf::from(editor.new_folder.trim());
                        let valid = path.is_dir() && !folders.contains(&path);
                        let add = ui
                            .add_enabled(valid, egui::Button::new(ui::glyph(Icon::Plus)))
                            .on_hover_text("Add folder")
                            .clicked()
                            || (valid
                                && input.lost_focus()
                                && ui.input(|i| i.key_pressed(egui::Key::Enter)));
                        if add {
                            folders.push(path);
                            editor.new_folder.clear();
                        }
                    });
                    let favs = Locations::favorites(ctx);
                    if !favs.locations.is_empty() {
                        ui.horizontal_wrapped(|ui| {
                            ui.weak("Quick add:");
                            for fav in &favs.locations {
                                let p = PathBuf::from(fav.path.as_ref());
                                if !folders.contains(&p)
                                    && ui.small_button(fav.name.as_ref()).clicked()
                                {
                                    folders.push(p);
                                }
                            }
                        });
                    }
                }

                ui.add_space(6.0);
                let preview = query::format(&editor.query);
                ui.weak(if preview.is_empty() {
                    "Matches everything".to_owned()
                } else if editor.query.invert {
                    format!("Query: {preview} (inverted)")
                } else {
                    format!("Query: {preview}")
                });
                ui.separator();
                let valid = !editor.name.trim().is_empty()
                    && !name_taken
                    && !matches!(&editor.scope, SavedScope::Folders(f) if f.is_empty());
                ui.horizontal(|ui| {
                    save = ui.add_enabled(valid, egui::Button::new("Save")).clicked();
                    run = ui
                        .add_enabled(valid, egui::Button::new("Save and run"))
                        .clicked();
                    cancel = ui.button("Cancel").clicked();
                });
            });
        if (save || run)
            && let Some(editor) = self.saved_editor.take()
        {
            self.finish_saved_search_editor(ctx, editor, run);
            ActionToPerform::CloseActiveModalWindow.schedule(ctx);
        } else if cancel || modal.should_close() || super::file_ops::escape_pressed(ctx) {
            self.saved_editor = None;
            ActionToPerform::CloseActiveModalWindow.schedule(ctx);
        }
    }

    pub(crate) fn finish_saved_search_editor(
        &mut self,
        ctx: &Context,
        editor: SavedSearchEditor,
        run: bool,
    ) {
        let name = editor.name.trim().to_owned();
        let id = editor
            .id
            .unwrap_or_else(|| saved_list(&self.tabs).next_id());
        let saved = SavedSearch {
            id,
            name: name.clone(),
            query: editor.query,
            scope: editor.scope,
        };
        let current = self.tabs.get_current_tab().map(|tab| tab.id.number());
        self.tabs
            .send_to_core(dirfleet_core::app::Event::PutSavedSearch {
                saved: dirfleet_core::app::SharedSavedSearch(saved),
                attach: editor.attach_to_tab.map(TabId::number),
                run: current.filter(|_| run),
            });
        if run {
            self.follow_core(ctx);
        } else if editor.attach_to_tab.is_some() {
            self.toast(
                dirfleet_core::app::ToastKind::Success,
                format!("Saved \"{name}\""),
            );
        }
    }
}

fn saved_search_menu(ui: &mut Ui, item: &SavedSearch, index: usize, count: usize) {
    let id = item.id;
    if ui.button("Run").clicked() {
        ActionToPerform::RunSavedSearch {
            id,
            target: RunTarget::ActiveTab,
        }
        .schedule(ui.ctx());
        ui.close();
    }
    if ui.button("Run in new tab").clicked() {
        ActionToPerform::RunSavedSearch {
            id,
            target: RunTarget::NewTab,
        }
        .schedule(ui.ctx());
        ui.close();
    }
    ui.separator();
    if ui.button("Edit…").clicked() {
        ActionToPerform::EditSavedSearch(id).schedule(ui.ctx());
        ui.close();
    }
    if ui.button("Duplicate").clicked() {
        ActionToPerform::DuplicateSavedSearch(id).schedule(ui.ctx());
        ui.close();
    }
    if ui.button("Copy query").clicked() {
        ui.ctx().copy_text(query::format(&item.query));
        ui.close();
    }
    ui.separator();
    if ui
        .add_enabled(index > 0, egui::Button::new("Move up"))
        .clicked()
    {
        ActionToPerform::MoveSavedSearch { id, to: index - 1 }.schedule(ui.ctx());
        ui.close();
    }
    if ui
        .add_enabled(index + 1 < count, egui::Button::new("Move down"))
        .clicked()
    {
        ActionToPerform::MoveSavedSearch { id, to: index + 1 }.schedule(ui.ctx());
        ui.close();
    }
    ui.separator();
    if ui.button("Delete").clicked() {
        ActionToPerform::DeleteSavedSearch(id).schedule(ui.ctx());
        ui.close();
    }
}
