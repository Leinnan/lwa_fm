use super::keymap::{self, Command};
use super::search::{Age, Chip, Cmp, FileKind};
use super::{
    ActionToPerform, App, DisplayType, MatchMode, SavedSearches, Search, SearchTermType, Sort,
    commands::TabAction,
    directory_view_settings::{DirectoryViewSettings, change_folder_view},
    dock::TabData,
    ui::{self, Palette},
};
use crate::app::dock::TabId;
use crate::locations::Locations;
use crate::widgets::chip_input;
use egui::{Ui, Vec2};
use lucide_icons::Icon;
use std::{
    ops::Deref,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Default)]
pub struct TopDisplayPath(Vec<TopDisplayPathPart>);

impl Deref for TopDisplayPath {
    type Target = Vec<TopDisplayPathPart>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

#[derive(Debug, Clone)]
pub struct TopDisplayPathPart {
    pub text: String,
    pub path: String,
}

impl TopDisplayPath {
    /// Purely lexical: no filesystem access, so it is cheap to call on every
    /// navigation or settings change. Sub-folder lists are read lazily when a
    /// breadcrumb's context menu is opened.
    pub fn build(&mut self, current_path: &Path) {
        #[cfg(feature = "profiling")]
        puffin::profile_function!("TopDisplayPath::build");
        self.0.clear();
        let mut path: String = String::new();

        #[allow(unused_variables)] // not used on linux
        for (i, e) in current_path.iter().enumerate() {
            #[cfg(windows)]
            let text = match &i {
                0 => {
                    let Some(s) = e.to_str() else {
                        continue;
                    };
                    let last_two_chars: String = s.chars().rev().take(2).collect();
                    path += &last_two_chars.chars().rev().collect::<String>();
                    path.push(std::path::MAIN_SEPARATOR);
                    continue;
                }
                1 => path.clone(),
                _ => {
                    let Some(s) = e.to_str() else {
                        return;
                    };
                    path += s;
                    path.push(std::path::MAIN_SEPARATOR);
                    s.to_string()
                }
            };
            #[cfg(not(windows))]
            let text = {
                let Some(part) = e.to_str() else {
                    continue;
                };
                if !part.starts_with('/') && !path.ends_with('/') {
                    path += "/";
                }
                path += part;
                part.to_string()
            };
            self.0.push(TopDisplayPathPart {
                text,
                path: path.clone(),
            });
        }
    }
}

impl App {
    /// The address bar in the Recycle Bin view: its name and "Empty".
    fn trash_display(tab: &TabData, ui: &mut Ui) {
        ui.label(ui::glyph(Icon::Trash2));
        ui.strong(crate::fileops::trash_bin::LABEL);
        if !tab.rows.listing.is_empty() && ui.button("Empty…").clicked() {
            ActionToPerform::ConfirmEmptyTrash.schedule(ui.ctx());
        }
    }

    /// The address bar: breadcrumbs in a field whose empty part edits the
    /// path when clicked, as in Explorer.
    fn path_field(tab: &mut TabData, ui: &mut Ui) {
        let side = ui::control_height(ui);
        let (rect, background) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), side), egui::Sense::click());
        let editable = tab.current_path.single_path().is_some() && !tab.current_path.is_trash();
        background
            .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, editable, "Edit path"));
        let background = background
            .on_hover_text(keymap::tooltip(ui.ctx(), Command::FocusAddress))
            .on_hover_cursor(egui::CursorIcon::Text);
        if background.clicked() && editable && tab.path_edit.is_none() {
            ActionToPerform::ToggleTopEdit.schedule(ui.ctx());
        }
        let editing = tab.path_edit.is_some();
        if !editing {
            let palette = Palette::of(ui);
            let stroke = if background.hovered() {
                palette.text_weak
            } else {
                palette.border
            };
            ui.painter().rect(
                rect,
                ui::control_radius(ui),
                palette.card_bg,
                egui::Stroke::new(1.0_f32, stroke),
                egui::StrokeKind::Inside,
            );
        }
        let inner = if editing {
            rect
        } else {
            rect.shrink2(Vec2::new(4.0, 0.0))
        };
        let mut path_ui = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("path_controls")
                .max_rect(inner)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        path_ui.set_clip_rect(inner);
        let tab_id = tab.id;
        let show_hidden = tab.show_hidden;
        let mut close_editor = false;
        match (tab.current_path.single_path(), &mut tab.path_edit) {
            (Some(path), Some(info)) => {
                close_editor =
                    super::path_editor::show(tab_id, info, &path, show_hidden, &mut path_ui);
            }
            _ if tab.current_path.is_trash() => Self::trash_display(tab, &mut path_ui),
            (Some(_), None) => {
                // The chevrons between crumbs make the spacing.
                path_ui.spacing_mut().item_spacing.x = 0.0;
                super::breadcrumbs::show(&mut path_ui, tab);
            }
            (None, _) if tab.current_path.multiple_paths() => {
                let sv = tab.search_view.as_ref();
                let origin = sv
                    .map(|s| s.origin_title.as_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Back");
                let btn_job = dropdown_job(&path_ui, Some(Icon::ArrowLeft), origin, Palette::of(&path_ui).text, false);
                if path_ui
                    .small_button(btn_job)
                    .on_hover_text("Return to folder (close search)")
                    .clicked()
                {
                    ActionToPerform::CoreEvent(Box::new(dirfleet_core::app::Event::CloseSearch {
                        tab: tab_id.number(),
                    }))
                    .schedule(path_ui.ctx());
                }
                path_ui.separator();
                let label = sv.map_or("Favorites", |s| s.scope_name.as_str());
                let icon = if sv.is_some_and(|s| s.scope_name.starts_with("Favorites")) {
                    Icon::Star
                } else {
                    Icon::FolderSearch
                };
                path_ui.label(ui::glyph(icon).size(13.0).color(Palette::of(&path_ui).accent));
                path_ui.strong(label);
            }
            (None, _) => {
                path_ui.add(egui::Label::new(tab.current_path.get_name_from_path()).truncate());
            }
        }
        if close_editor {
            tab.path_edit = None;
        }
    }

    #[allow(clippy::too_many_lines)]
    pub(crate) fn top_panel(&mut self, root: &mut Ui) {
        let ctx = &root.ctx().clone();
        let layout = ui::PanelLayout::new(
            ctx.content_rect().width(),
            self.settings.panels.sidebar_shown,
            self.settings.inspector_visible,
        );
        // Show what is on screen, not the preference: narrow windows hide
        // the panels whatever the setting.
        let window = self.tabs.window();
        let sidebar = layout.sidebar || window.sidebar_overlay;
        let inspector = layout.inspector || window.inspector_overlay;
        let other_pane = self
            .tabs
            .core_view()
            .window(window.id.number())
            .is_some_and(|window| window.other_pane.is_some());
        // What Undo and Redo would do, as the core words it.
        let undo = self.tabs.core_view().undo.clone();
        let redo = self.tabs.core_view().redo.clone();
        let has_favorites = !Locations::favorites(ctx).locations.is_empty();
        let core_settings = self.tabs.core_view().settings.clone();
        let current_scope_tab = self
            .tabs
            .get_current_index()
            .and_then(|id| self.tabs.shown_in_core(id))
            .map(|ct| ct.scope.clone())
            .unwrap_or_default();
        let core_favorites: Vec<String> = self
            .tabs
            .core_view()
            .favorites
            .iter()
            .map(|f| f.path.clone())
            .collect();
        let mut inline_search = false;
        let mut search_out = SearchBarOutput {
            before: self
                .tabs
                .get_current_tab()
                .and_then(|tab| tab.search.clone()),
            ..SearchBarOutput::default()
        };
        let search_ctx = UnifiedSearchCtx {
            has_favorites,
            settings: &core_settings,
        };
        // A fixed height: a resizable panel keeps whatever height it once
        // had in memory, and the bar used to grow and never shrink back.
        let margin = ui::toolbar_margin(root);
        let height = ui::control_height(root) + margin.sum().y;
        egui::Panel::top("top_panel")
            .resizable(false)
            .exact_size(height)
            .frame(
                egui::Frame::new()
                    .fill(
                        egui_mev_theme::Theme::of(ctx)
                            .palette(ctx.global_style().visuals.dark_mode)
                            .toolbar_bg,
                    )
                    .inner_margin(margin),
            )
            .show(root, |ui| {
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    // The core keeps each tab's history.
                    let (back, forward) = self
                        .tabs
                        .get_current_index()
                        .and_then(|id| self.tabs.shown_in_core(id))
                        .map_or((false, false), |tab| (tab.nav.back, tab.nav.forward));
                    let Some(tab) = self.tabs.get_current_tab() else {
                        return;
                    };
                    ui.add_enabled_ui(back, |ui| {
                        if toolbar_button(ui, Icon::ArrowLeft, Command::Back, false).clicked() {
                            ActionToPerform::RunCommand(Command::Back).schedule(ui.ctx());
                        }
                    });
                    ui.add_enabled_ui(forward, |ui| {
                        if toolbar_button(ui, Icon::ArrowRight, Command::Forward, false).clicked() {
                            ActionToPerform::RunCommand(Command::Forward).schedule(ui.ctx());
                        }
                    });
                    ui.add_enabled_ui(tab.current_path.parent().is_some(), |ui| {
                        if toolbar_button(ui, Icon::ArrowUp, Command::Up, false).clicked()
                            && let Some(parent) = tab.current_path.parent()
                        {
                            TabAction::ChangePaths(crate::app::dock::existing_dir(parent))
                                .schedule_tab(ui.ctx(), tab.id);
                        }
                    });
                    // Decide from the space left what fits beside the path,
                    // giving up the search field first, then the view controls.
                    // Search and More always stay.
                    let step = ui::control_height(ui) + ui.spacing().item_spacing.x;
                    let spare = 2.0f32.mul_add(-step, ui.available_width());
                    let with_view = 3.0f32.mul_add(-step, spare) >= MIN_PATH_WIDTH;
                    let left = if with_view {
                        3.0f32.mul_add(-step, spare)
                    } else {
                        spare
                    };
                    // The search field takes the bar's space while it is in
                    // use; the path then makes do with less.
                    let gap = ui.spacing().item_spacing.x;
                    let idle_width = (left * 0.25).clamp(240.0, 320.0);
                    let inline = left - idle_width - gap >= MIN_PATH_WIDTH;
                    let field_width = if tab.search.is_some() {
                        (left - gap - MIN_SEARCHING_PATH_WIDTH).clamp(idle_width, 580.0)
                    } else {
                        idle_width
                    };
                    inline_search = inline && (tab.search.is_none() || field_width >= 420.0);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        more_menu(
                            ui,
                            tab,
                            MoreMenu {
                                undo: undo.as_deref(),
                                redo: redo.as_deref(),
                                with_view: !with_view,
                                sidebar,
                                inspector,
                                other_pane,
                            },
                        );
                        if with_view {
                            view_group(ui, tab);
                        }
                        if inline {
                            ui.allocate_ui_with_layout(
                                Vec2::new(field_width, ui::control_height(ui)),
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| toolbar_search_field(ui, tab, &search_ctx, &mut search_out),
                            );
                        } else if toolbar_button(
                            ui,
                            Icon::Search,
                            Command::FocusSearch,
                            tab.search.is_some(),
                        )
                        .clicked()
                        {
                            ActionToPerform::RunCommand(Command::FocusSearch).schedule(ui.ctx());
                        }
                        Self::path_field(tab, ui);
                    });
                });
            });
        self.search_panel(
            root,
            inline_search,
            search_out,
            &current_scope_tab,
            &core_favorites,
        );
    }
    /// The unified contextual filter strip under the top bar (and the search
    /// input itself when the top bar had no room). All options live inside the
    /// search bar's Scope pill and Settings popover (`⚙`).
    #[allow(clippy::too_many_lines)]
    fn search_panel(
        &mut self,
        root: &mut Ui,
        inline: bool,
        mut out: SearchBarOutput,
        current_scope: &[String],
        core_favorites: &[String],
    ) {
        let ctx = &root.ctx().clone();
        let saved = super::saved_searches::saved_list(&self.tabs);
        let core_settings = self.tabs.core_view().settings.clone();
        let recent_searches = self.tabs.core_view().recent_searches.clone();
        let tags_list = self.tabs.core_view().tags.clone();
        let Some(tab) = self.tabs.get_current_tab() else {
            return;
        };
        if tab.search.is_none() {
            ctx.data_mut(|data| data.remove::<bool>(egui::Id::unique(("search_focus", tab.id))));
            return;
        }
        let tab_id = tab.id;
        let favorites_scope = tab
            .search_view
            .as_ref()
            .is_some_and(|sv| sv.scope == dirfleet_core::app::SearchScope::Favorites)
            || tab.current_path.multiple_paths();
        let loading = tab.load.is_loading();
        let result_count = tab.rows.order.len();
        let was_searching = tab.is_searching();
        let sv = tab.search_view.clone();
        let awaiting_query = sv.as_ref().is_some_and(|s| s.awaiting_query);
        let walk_stopped = sv.as_ref().is_some_and(|s| s.stopped);
        let content_pending = sv.as_ref().is_some_and(|s| s.content_pending);
        let scanned = sv.as_ref().map_or(0, |s| s.scanned);
        let favorites = Locations::favorites(ctx);
        let has_favorites = !favorites.locations.is_empty();
        let field_id = egui::Id::unique(("search_field", tab_id));
        let (extensions, folders) = search_suggestions(ctx, tab, field_id);
        let ac_extensions = common_extensions_cached(ctx, tab);
        let ac_folders = chip_input::folder_choices(
            tab.current_path.single_path().as_deref(),
            favorites
                .locations
                .iter()
                .map(|l| (l.name.to_string(), PathBuf::from(l.path.as_ref()))),
        );
        let search_ctx = UnifiedSearchCtx {
            has_favorites,
            settings: &core_settings,
        };
        let tab_saved_scope = if !favorites_scope {
            super::search::SavedScope::CurrentFolder
        } else if !core_favorites.is_empty() && current_scope == core_favorites {
            super::search::SavedScope::Favorites
        } else if !current_scope.is_empty() {
            super::search::SavedScope::Folders(current_scope.iter().map(PathBuf::from).collect())
        } else {
            super::search::SavedScope::Favorites
        };
        let search = tab.search.as_mut().expect("search exists");
        let search_row = egui::Panel::top("search_row")
            .resizable(false)
            .frame(
                egui::Frame::new()
                    .fill(
                        egui_mev_theme::Theme::of(ctx)
                            .palette(ctx.global_style().visuals.dark_mode)
                            .toolbar_bg,
                    )
                    .inner_margin(egui::Margin::symmetric(12, 5)),
            )
            .show(root, |ui| {
                // ── Row 1: unified search box when the top bar had no room ──
                if !inline {
                    let hint = format!("Search {}", tab.current_path.get_name_from_path());
                    unified_search_input(
                        ui,
                        tab_id,
                        search,
                        &hint,
                        favorites_scope,
                        false,
                        (&extensions, &folders),
                        &search_ctx,
                        &mut out,
                    );
                    ui.add_space(4.0);
                }

                // ── Single calm contextual filter strip ─────────────────────
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    ui.menu_button("+ Filter", |ui| {
                        match filter_menu(ui, search, &tags_list) {
                            Some(FilterAdded::Changed(label)) => out.commit = Some(label),
                            Some(FilterAdded::Edit(index, is_new)) => {
                                chip_input::edit_chip(&ctx, field_id, index, is_new);
                            }
                            None => {}
                        }
                    })
                    .response
                    .on_hover_text("Add a filter for type, date, size, extension, tag, contents or folder");

                    quick_filter_pills(ui, field_id, search, &tags_list, &mut out);

                    let palette = Palette::of(ui);
                    let invert_label =
                        egui::RichText::new(if search.invert { "Inverted" } else { "Invert" })
                            .small()
                            .color(if search.invert {
                                palette.accent
                            } else {
                                palette.text
                            });
                    let invert_btn = ui
                        .add(
                            egui::Button::new(invert_label)
                                .selected(search.invert)
                                .frame(search.invert),
                        )
                        .on_hover_text(if search.invert {
                            "Showing items that do NOT match this filter (Alt+I)"
                        } else {
                            "Show items that do NOT match this filter (Alt+I)"
                        });
                    if invert_btn.clicked() {
                        search.invert = !search.invert;
                        out.commit = Some(if search.invert {
                            "invert filter".to_owned()
                        } else {
                            "match filter".to_owned()
                        });
                    }

                    wrap_unless_room(ui, SEARCH_STATUS_WIDTH);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        saved_controls(ui, search, &tab_saved_scope, &saved, &mut out);
                        ui.separator();
                        if loading {
                            if ui.small_button("Stop").on_hover_text("Stop searching").clicked() {
                                out.stop = true;
                            }
                            ui.spinner();
                        } else if walk_stopped && was_searching {
                            if ui
                                .small_button("Resume")
                                .on_hover_text("Restart the stopped search")
                                .clicked()
                            {
                                out.resume = true;
                            }
                        }
                        if content_pending {
                            ui.colored_label(
                                ui.visuals().warn_fg_color,
                                "Press Enter to search file contents",
                            );
                        } else if scanned > 0 {
                            ui.weak(format!("{scanned} files scanned"));
                        }
                        if was_searching && !awaiting_query {
                            let label = if walk_stopped {
                                format!("Stopped at {result_count}")
                            } else {
                                match result_count {
                                    0 if loading => "Searching…".to_owned(),
                                    0 => "No results".to_owned(),
                                    1 => "1 result".to_owned(),
                                    n => format!("{n} results"),
                                }
                            };
                            ui.weak(label);
                        }
                    });
                });
            });

        // ── Live autocomplete dropdown anchored beneath the search bar & filter strip ─
        if let Some(mut anchor) = out.ac_anchor
            && !chip_input::is_editing(ctx, field_id)
        {
            anchor.max.y = anchor.max.y.max(search_row.response.rect.bottom());
            let ac_input = crate::app::search::autocomplete::AutocompleteInput {
                search,
                cursor_char: out.cursor_char,
                recent: &recent_searches,
                saved: &saved.searches,
                extensions: &ac_extensions,
                tags: &tags_list,
                folders: &ac_folders,
            };
            if let Some(action) = crate::app::search::autocomplete::show(
                ctx,
                field_id,
                anchor,
                out.field_focused,
                out.text_changed,
                &ac_input,
            ) {
                match action {
                    crate::app::search::autocomplete::AutocompleteAction::InsertPrefix(prefix) => {
                        replace_active_token_with_prefix(search, out.cursor_char, &prefix);
                        ctx.memory_mut(|m| m.request_focus(field_id));
                    }
                    crate::app::search::autocomplete::AutocompleteAction::AddChip {
                        replace,
                        chip,
                    } => {
                        let (start, end) = replace;
                        if start <= end && end <= search.value.len() {
                            search.value.replace_range(start..end, "");
                            search.value = search.value.split_whitespace().collect::<Vec<_>>().join(" ");
                            if !search.value.is_empty() {
                                search.value.push(' ');
                            }
                        }
                        if let Some(label) = search.add_chip(chip) {
                            out.commit = Some(label);
                        }
                        ctx.memory_mut(|m| m.request_focus(field_id));
                    }
                    crate::app::search::autocomplete::AutocompleteAction::RunSaved(id) => {
                        out.run_saved = Some(id);
                    }
                    crate::app::search::autocomplete::AutocompleteAction::RunRecent(recent) => {
                        let parsed = super::search::query::parse(&recent.query);
                        search.value.clear();
                        search.chips = parsed.chips;
                        if parsed.any {
                            search.match_mode = MatchMode::Any;
                        }
                        if recent.depth > 1 {
                            search.depth = recent.depth as usize;
                        }
                        out.commit = Some("run recent search".to_owned());
                        if recent.favorites && has_favorites && !favorites_scope {
                            out.switch_favorites = Some(true);
                        }
                    }
                    crate::app::search::autocomplete::AutocompleteAction::DeleteRecent(idx) => {
                        out.delete_recent = Some(idx);
                    }
                    crate::app::search::autocomplete::AutocompleteAction::ClearRecent => {
                        out.clear_recent = true;
                    }
                }
            }
        }

        if out.to_results && !tab.rows.order.is_empty() {
            tab.core_events.push(dirfleet_core::app::Event::MoveCursor {
                tab: tab.id.number(),
                row: 0,
                command: false,
                shift: false,
            });
        }
        if out.open_custom_folders
            && let Some(s) = tab.search.as_mut()
        {
            s.chips.push(Chip::In(PathBuf::new()));
            chip_input::edit_chip(ctx, field_id, s.chips.len() - 1, true);
        }
        // Snapshot the edited search and end the borrow of `tab` before
        // calling methods on `self` / `self.tabs`.
        let edited = tab.search.clone();
        let tab_number = tab_id.number();
        let _ = tab;
        if out.close {
            self.tabs
                .send_to_core(dirfleet_core::app::Event::CloseSearch { tab: tab_number });
        } else if out.escape {
            self.tabs
                .send_to_core(dirfleet_core::app::Event::SearchEscape { tab: tab_number });
        } else if edited != out.before {
            self.tabs
                .edit_search(tab_id, edited.as_ref(), out.commit.is_some());
        }
        if let Some(on) = out.switch_favorites {
            TabAction::SearchInFavorites(on).schedule_tab(ctx, tab_id);
        }
        if out.save_defaults
            && let Some(s) = &edited
        {
            let fav_depth = if favorites_scope {
                s.depth.max(1) as u32
            } else {
                core_settings.search_favorites_depth.max(1)
            };
            let folder_depth = if favorites_scope {
                core_settings.search_default_depth.max(1)
            } else {
                s.depth.max(1) as u32
            };
            self.tabs
                .send_to_core(dirfleet_core::app::Event::SetSearchDefaults {
                    depth: folder_depth,
                    favorites_depth: fav_depth,
                    skip_ignored: s.skip_ignored,
                    case_sensitive: s.case_sensitive,
                });
            self.toast(
                dirfleet_core::app::ToastKind::Success,
                "Saved current search options as default".to_owned(),
            );
        }
        if out.reset_defaults {
            self.tabs
                .send_to_core(dirfleet_core::app::Event::SetSearchDefaults {
                    depth: 1,
                    favorites_depth: super::search::UNLIMITED_DEPTH_U32,
                    skip_ignored: false,
                    case_sensitive: false,
                });
            self.toast(
                dirfleet_core::app::ToastKind::Info,
                "Reset search defaults".to_owned(),
            );
        }
        if out.stop {
            self.tabs
                .send_to_core(dirfleet_core::app::Event::StopSearch { tab: tab_number });
        }
        if out.resume {
            self.tabs
                .send_to_core(dirfleet_core::app::Event::ResumeSearch { tab: tab_number });
        }
        if out.clear_recent {
            self.tabs
                .send_to_core(dirfleet_core::app::Event::ClearRecentSearches);
        }
        if let Some(idx) = out.delete_recent {
            self.tabs
                .send_to_core(dirfleet_core::app::Event::DeleteRecentSearch {
                    index: u32::try_from(idx).unwrap_or(u32::MAX),
                });
        }
        if let Some(id) = out.run_saved {
            self.run_saved_search(ctx, id, super::saved_searches::RunTarget::ActiveTab);
        }
        match out.saved_action {
            Some(SavedAction::Save) => self.open_save_dialog(ctx),
            Some(SavedAction::Update) => self.update_saved_from_tab(ctx),
            Some(SavedAction::Revert) => self.revert_to_saved(ctx),
            Some(SavedAction::Edit(id)) => self.open_edit_dialog(ctx, id),
            None => {}
        }
    }
    pub(crate) fn bottom_panel(&mut self, root: &mut Ui) {
        let ctx = &root.ctx().clone();
        egui::Panel::bottom("bottomPanel")
            .resizable(false)
            .frame(
                egui::Frame::new()
                    .fill(
                        egui_mev_theme::Theme::of(ctx)
                            .palette(ctx.global_style().visuals.dark_mode)
                            .toolbar_bg,
                    )
                    .inner_margin(egui::Margin::symmetric(12, 4)),
            )
            .show(root, |ui| {
                ui.horizontal(|ui| {
                    let cut = self.tabs.cut.len();
                    let Some(tab) = self.tabs.get_current_tab() else {
                        return;
                    };
                    let count = tab.rows.order.len();
                    let total = tab.total_entry_count();
                    ui.weak(if count == total {
                        format!("{count} items")
                    } else {
                        format!("{count} of {total} items")
                    });
                    let selected = tab.selection.len();
                    if selected > 0 {
                        let bytes: u64 = tab
                            .selection
                            .rows()
                            .filter_map(|row| tab.rows.order.get(row))
                            .map(|&index| tab.rows.listing.meta(index as usize).size)
                            .sum();
                        let text = if bytes > 0 {
                            format!(
                                "{selected} selected · {}",
                                egui_mev_core::format::format_bytes(bytes)
                            )
                        } else {
                            format!("{selected} selected")
                        };
                        ui::badge(ui, &text);
                    }
                    if cut > 0 {
                        ui.weak(format!(
                            "{cut} cut · Ctrl+V to move {}",
                            if cut == 1 { "it" } else { "them" }
                        ));
                    }
                    if tab.load.is_loading() {
                        ui.spinner();
                        ui.weak(tab.load.progress().unwrap_or("Loading…"));
                    }
                    self.file_ops_status(ui);
                    self.plugin_jobs_ui(ui);
                    self.drive_status(ui);
                });
            });
    }
}
pub(super) fn breadcrumb_menu_entry(ui: &mut Ui, part: &TopDisplayPathPart) {
    if ui
        .button(if part.text.is_empty() {
            "/"
        } else {
            &part.text
        })
        .clicked()
    {
        if let Some(action) = ActionToPerform::path_from_str(&part.path, false) {
            action.schedule(ui.ctx());
        }
        ui.close();
    }
}
/// Sort radio buttons and the reverse toggle, shared by every sort menu.
pub fn sort_options(ui: &mut Ui, view: &mut DirectoryViewSettings) {
    for sort in Sort::ALL {
        ui.selectable_value(&mut view.sorting, sort, sort.label());
    }
    ui.separator();
    ui.add_enabled_ui(view.sorting != Sort::Random, |ui| {
        ui.checkbox(&mut view.invert_sort, "Reverse order");
    });
}

/// The ways the core can group the folder, while it lists it.
pub fn group_options(ui: &mut Ui, tab: &TabData) {
    let Some(mut group) = tab.view.group_by else {
        return;
    };
    let before = group;
    for choice in dirfleet_core::GroupBy::ALL {
        ui.selectable_value(&mut group, choice, choice.label());
    }
    if group != before {
        ActionToPerform::CoreEvent(Box::new(dirfleet_core::app::Event::SetGroupBy {
            tab: tab.id.number(),
            group,
        }))
        .schedule(ui.ctx());
    }
}

/// The Group by submenu, while the core lists the folder.
pub fn group_submenu(ui: &mut Ui, tab: &TabData) {
    if tab.view.group_by.is_some() {
        ui.menu_button("Group by", |ui| group_options(ui, tab));
    }
}

/// The Sort submenu used in context menus; saves the change for the folder.
pub fn sort_submenu(ui: &mut Ui, tab: &TabData) {
    let mut view = tab.view_settings();
    ui.menu_button("Sort by", |ui| sort_options(ui, &mut view));
    change_folder_view(ui.ctx(), tab, view.applied_to(tab.folder_view));
}

/// The narrowest the path field gets before controls beside it give way,
/// and while a search in the bar is using its space.
const MIN_PATH_WIDTH: f32 = 320.0;
const MIN_SEARCHING_PATH_WIDTH: f32 = 200.0;

/// A top-bar button for `command`: named after it, with its shortcut in the
/// tooltip.
fn toolbar_button(ui: &mut Ui, icon: Icon, command: Command, active: bool) -> egui::Response {
    ui::icon_button_named(
        ui,
        icon,
        command.label(),
        &keymap::tooltip(ui.ctx(), command),
        active,
    )
}

/// Sort, then List and Grid as one segment. The bar lays them out right to
/// left, so they are added in that order.
fn view_group(ui: &mut Ui, tab: &TabData) {
    let mut view = tab.view_settings();
    ui::icon_menu_button(ui, Icon::ArrowUpDown, "Sort files", |ui| {
        ui.strong("Sort by");
        sort_options(ui, &mut view);
        if tab.view.group_by.is_some() {
            ui.separator();
            ui.strong("Group by");
            group_options(ui, tab);
        }
    });
    let grid = view.display_type == DisplayType::Icons;
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        if toolbar_button(ui, Icon::Grid2x2, Command::ViewGrid, grid).clicked() {
            view.display_type = DisplayType::Icons;
        }
        if toolbar_button(ui, Icon::List, Command::ViewList, !grid).clicked() {
            view.display_type = DisplayType::List;
        }
    });
    change_folder_view(ui.ctx(), tab, view.applied_to(tab.folder_view));
}

/// The view choices as menu items, for when the bar has no room for them.
fn view_menu_items(ui: &mut Ui, tab: &TabData) {
    let mut view = tab.view_settings();
    ui.selectable_value(&mut view.display_type, DisplayType::List, "List view");
    ui.selectable_value(&mut view.display_type, DisplayType::Icons, "Grid view");
    ui.menu_button("Sort by", |ui| sort_options(ui, &mut view));
    group_submenu(ui, tab);
    change_folder_view(ui.ctx(), tab, view.applied_to(tab.folder_view));
}

/// What the More menu shows besides its fixed entries.
#[derive(Clone, Copy)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "what the menu shows, entry by entry"
)]
struct MoreMenu<'a> {
    undo: Option<&'a str>,
    redo: Option<&'a str>,
    /// The view choices, when the bar has no room for them.
    with_view: bool,
    /// Whether the sidebar and the inspector are on screen.
    sidebar: bool,
    inspector: bool,
    /// The window has a second pane, for the two-pane commands.
    other_pane: bool,
}

fn more_menu(ui: &mut Ui, tab: &TabData, more: MoreMenu<'_>) {
    let MoreMenu {
        undo,
        redo,
        with_view,
        sidebar,
        inspector,
        other_pane,
    } = more;
    ui::icon_menu_button(ui, Icon::Ellipsis, "More actions", |ui| {
        if with_view {
            view_menu_items(ui, tab);
            ui.separator();
        }
        keymap::menu_toggle(ui, Command::ToggleSidebar, sidebar);
        keymap::menu_toggle(ui, Command::ToggleInspector, inspector);
        ui.separator();
        let mut hidden = tab.folder_view.show_hidden;
        if ui.checkbox(&mut hidden, "Show hidden files").changed() {
            change_folder_view(
                ui.ctx(),
                tab,
                dirfleet_core::app::FolderView {
                    show_hidden: hidden,
                    ..tab.folder_view
                },
            );
            TabAction::RequestFilesRefresh.schedule_tab(ui.ctx(), tab.id);
        }
        if tab.current_path.single_path().is_some() && ui.button("Open in terminal").clicked() {
            ActionToPerform::CoreEvent(Box::new(dirfleet_core::app::Event::OpenInTerminal {
                tab: tab.id.number(),
            }))
            .schedule(ui.ctx());
            ui.close();
        }
        keymap::menu_button(ui, Command::Refresh);
        keymap::menu_button(ui, Command::FocusAddress);
        if ui.button("Open folder…").clicked() {
            ActionToPerform::CoreEvent(Box::new(dirfleet_core::app::Event::OpenFolder {
                tab: tab.id.number(),
            }))
            .schedule(ui.ctx());
            ui.close();
        }
        keymap::menu_button(ui, Command::NewFolder);
        keymap::menu_button(ui, Command::SelectByPattern);
        if tab.current_path.single_path().is_some() {
            keymap::menu_button(ui, Command::FindDuplicates);
        }
        let shown = tab
            .current_path
            .single_path()
            .map(|path| path.to_string_lossy().into_owned());
        crate::app::remote_ui::server_menu_items(ui, tab.id.number(), shown.as_deref());
        if other_pane {
            keymap::menu_button(ui, Command::SwapPanes);
            keymap::menu_button(ui, Command::MirrorPane);
            keymap::menu_button(ui, Command::CompareFolders);
        }
        keymap::menu_button_labeled(
            ui,
            Command::Undo,
            &undo.map_or_else(|| "Undo".to_owned(), |l| format!("Undo {l}")),
            undo.is_some(),
        );
        keymap::menu_button_labeled(
            ui,
            Command::Redo,
            &redo.map_or_else(|| "Redo".to_owned(), |l| format!("Redo {l}")),
            redo.is_some(),
        );
        ui.separator();
        keymap::menu_button(ui, Command::Settings);
        keymap::menu_button(ui, Command::Palette);
        keymap::menu_button(ui, Command::ShortcutHelp);
    });
}

/// Shared context passed into the unified search field (inline or stacked).
struct UnifiedSearchCtx<'a> {
    has_favorites: bool,
    settings: &'a dirfleet_core::app::Settings,
}

/// The search field in the top bar. Idle, it looks like the search input and
/// opens the search as soon as it gets focus (forwarding any first keystroke
/// so nothing is dropped); open, it is the unified search bar.
fn toolbar_search_field(
    ui: &mut Ui,
    tab: &mut TabData,
    search_ctx: &UnifiedSearchCtx<'_>,
    out: &mut SearchBarOutput,
) {
    let ctx = ui.ctx().clone();
    let hint = format!("Search {}", tab.current_path.get_name_from_path());
    let field_id = egui::Id::unique(("search_field", tab.id));
    if tab.search.is_none() {
        let mut idle = Search::default();
        let input = chip_input::chip_input(
            ui,
            egui::Id::unique(("search_field_idle", tab.id)),
            &mut idle,
            &hint,
            &chip_input::ChipContext {
                extensions: &[],
                folders: &[],
            },
        );
        if input.text_changed || input.text.is_some_and(|text| text.gained_focus()) {
            let tab_id = tab.id;
            ActionToPerform::CoreEvent(Box::new(dirfleet_core::app::Event::OpenSearch {
                tab: tab_id.number(),
            }))
            .schedule(ui.ctx());
            if !idle.value.is_empty() {
                ActionToPerform::CoreEvent(Box::new(dirfleet_core::app::Event::EditSearchQuery {
                    tab: tab_id.number(),
                    text: idle.value,
                    chips: dirfleet_core::app::SharedChips::default(),
                    record: false,
                }))
                .schedule(ui.ctx());
            }
            ctx.data_mut(|data| data.remove::<bool>(egui::Id::unique(("search_focus", tab_id))));
        }
        return;
    }
    let favorites_scope = tab
        .search_view
        .as_ref()
        .is_some_and(|sv| sv.scope == dirfleet_core::app::SearchScope::Favorites)
        || tab.current_path.multiple_paths();
    let (extensions, folders) = search_suggestions(&ctx, tab, field_id);
    let search = tab.search.as_mut().expect("search exists");
    unified_search_input(
        ui,
        tab.id,
        search,
        &hint,
        favorites_scope,
        true,
        (&extensions, &folders),
        search_ctx,
        out,
    );
}

/// Suggestions for the pill editors, gathered only while one is open.
fn search_suggestions(
    ctx: &egui::Context,
    tab: &TabData,
    field_id: egui::Id,
) -> (Vec<String>, Vec<(String, PathBuf)>) {
    if !chip_input::is_editing(ctx, field_id) {
        return (Vec::new(), Vec::new());
    }
    let favorites = Locations::favorites(ctx);
    (
        common_extensions(tab),
        chip_input::folder_choices(
            tab.current_path.single_path().as_deref(),
            favorites
                .locations
                .iter()
                .map(|l| (l.name.to_string(), PathBuf::from(l.path.as_ref()))),
        ),
    )
}

/// Cached extension list for autocomplete (recomputed only when listing changes).
fn common_extensions_cached(ctx: &egui::Context, tab: &TabData) -> Vec<String> {
    let key = egui::Id::unique(("ac_exts", tab.id));
    let ptr = std::sync::Arc::as_ptr(&tab.rows.listing) as usize;
    if let Some((cached_ptr, exts)) = ctx.data(|d| d.get_temp::<(usize, Vec<String>)>(key))
        && cached_ptr == ptr
    {
        return exts;
    }
    let exts = common_extensions(tab);
    ctx.data_mut(|d| d.insert_temp(key, (ptr, exts.clone())));
    exts
}

/// Draws the unified search bar: `[Scope ▾] [chips...] [query] [×] [⚙] [✕]`.
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn unified_search_input(
    ui: &mut Ui,
    tab_id: TabId,
    search: &mut Search,
    hint: &str,
    favorites_scope: bool,
    single_line: bool,
    (extensions, folders): (&[String], &[(String, PathBuf)]),
    search_ctx: &UnifiedSearchCtx<'_>,
    out: &mut SearchBarOutput,
) {
    let field_id = egui::Id::unique(("search_field", tab_id));
    let ac_has_sel = crate::app::search::autocomplete::has_selection(ui.ctx(), field_id);
    let scope_label = if favorites_scope {
        "Favorites".to_owned()
    } else if search.is_unlimited() {
        "All".to_owned()
    } else if search.depth > 1 {
        super::search::depth_short_label(search.depth)
    } else {
        "Folder".to_owned()
    };
    let scope_icon = if favorites_scope {
        Icon::Star
    } else if search.depth > 1 {
        Icon::FolderTree
    } else {
        Icon::Folder
    };

    let mut switch_favorites = None;
    let mut open_custom_folders = false;
    let mut scope_commit = None;
    let mut settings_out = crate::app::search::settings_popover::SettingsPopoverOutput::default();
    let mut close_clicked = false;
    let has_favorites = search_ctx.has_favorites;
    let last_deep = search_ctx.settings.search_last_deep_depth.max(2) as usize;
    let core_settings = search_ctx.settings;
    let settings_id = egui::Id::unique(("search_settings_pop", tab_id));

    let input = chip_input::chip_input_ext(
        ui,
        field_id,
        search,
        hint,
        &chip_input::ChipContext {
            extensions,
            folders,
        },
        chip_input::ChipInputOptions {
            show_search_icon: true,
            suppress_nav_keys: ac_has_sel,
            single_line,
            leading: Some(Box::new(|ui: &mut Ui, s: &mut Search| {
                let palette = Palette::of(ui);
                let color = if favorites_scope {
                    palette.accent
                } else {
                    palette.text
                };
                let pill_text = dropdown_job(ui, Some(scope_icon), &scope_label, color, true);
                let btn = ui
                    .menu_button(pill_text, |ui| {
                        ui.strong("Look in");
                        if ui
                            .selectable_label(!favorites_scope && s.depth <= 1, "This folder only")
                            .clicked()
                        {
                            if favorites_scope {
                                switch_favorites = Some(false);
                            }
                            s.depth = 1;
                            scope_commit = Some("search this folder only".to_owned());
                            ui.close();
                        }
                        if ui
                            .selectable_label(
                                !favorites_scope && s.depth > 1,
                                format!("Include subfolders ({})", super::search::depth_short_label(last_deep)),
                            )
                            .clicked()
                        {
                            if favorites_scope {
                                switch_favorites = Some(false);
                            }
                            s.depth = last_deep;
                            scope_commit = Some("search subfolders".to_owned());
                            ui.close();
                        }
                        ui.add_enabled_ui(has_favorites, |ui| {
                            if ui
                                .selectable_label(favorites_scope, "Favorites (with subfolders)")
                                .on_hover_text(if has_favorites {
                                    "Search all favorite folders"
                                } else {
                                    "Add a folder to Favorites first"
                                })
                                .clicked()
                            {
                                switch_favorites = Some(true);
                                ui.close();
                            }
                        });
                        ui.separator();
                        if ui.button("Also search a folder…").clicked() {
                            open_custom_folders = true;
                            ui.close();
                        }
                    })
                    .response;
                btn.on_hover_text("Change where to search");
            })),
            trailing: Some(Box::new(|ui: &mut Ui, s: &mut Search| {
                // Note: right-to-left layout — Close goes outermost right, then Settings.
                let side = ui::control_height(ui) - 4.0;
                let close_btn = ui
                    .add_sized(
                        [side, side],
                        egui::Button::new(ui::glyph(Icon::X).size(13.0)).frame(false),
                    )
                    .on_hover_text("Close search (Esc)");
                close_btn.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::Role::Button, true, "Close search (Esc)")
                });
                close_clicked = close_btn.clicked();
                let gear_active = s.case_sensitive
                    || s.invert
                    || s.match_mode == MatchMode::Any
                    || s.skip_ignored
                    || s.depth > 1;
                let gear = ui
                    .add_sized(
                        [side, side],
                        egui::Button::new(ui::glyph(Icon::SlidersHorizontal).size(13.0))
                            .selected(gear_active)
                            .frame(gear_active),
                    )
                    .on_hover_text("Search settings (case, depth, .gitignore, syntax)");
                gear.widget_info(|| {
                    egui::WidgetInfo::selected(
                        egui::Role::Button,
                        true,
                        gear_active,
                        "Search settings",
                    )
                });
                egui::Popup::menu(&gear).show(|ui| {
                    settings_out = crate::app::search::settings_popover::show(
                        ui,
                        settings_id,
                        s,
                        core_settings,
                        favorites_scope,
                        has_favorites,
                    );
                });
            })),
        },
    );

    if let Some(on) = switch_favorites.or(settings_out.switch_favorites) {
        out.switch_favorites = Some(on);
    }
    if open_custom_folders || settings_out.open_custom_folders {
        out.open_custom_folders = true;
    }
    if settings_out.save_defaults {
        out.save_defaults = true;
    }
    if settings_out.reset_defaults {
        out.reset_defaults = true;
    }
    if let Some(label) = scope_commit.or(settings_out.commit).or(input.chips_changed) {
        out.commit = Some(label);
    }
    if close_clicked {
        out.close = true;
    }
    if input.submitted {
        out.to_results = true;
    }
    out.text_changed |= input.text_changed;
    out.cursor_char = input.cursor_char;
    out.ac_anchor = input.rect;

    let Some(response) = &input.text else {
        return;
    };
    let ctx = ui.ctx();
    let flag = egui::Id::unique(("search_focus", tab_id));
    if !ctx
        .data(|data| data.get_temp::<bool>(flag))
        .unwrap_or(false)
    {
        response.request_focus();
        ctx.data_mut(|data| data.insert_temp(flag, true));
    }
    out.field_focused = response.has_focus();
    // Esc clears text, then pills, then closes (when autocomplete didn't consume it).
    if !ac_has_sel
        && response.lost_focus()
        && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
    {
        out.escape = true;
        if !search.value.is_empty() || !search.chips.is_empty() {
            response.request_focus();
        }
    }
    let ac_open = crate::app::search::autocomplete::is_open(ui.ctx(), field_id);
    if !ac_open
        && response.has_focus()
        && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown))
    {
        response.surrender_focus();
        out.to_results = true;
    }
}

/// Replaces the token at `cursor_char` (or appends) with `prefix` (e.g. `ext:`).
fn replace_active_token_with_prefix(search: &mut Search, cursor_char: usize, prefix: &str) {
    if let Some((start, end, _)) = super::search::query::active_token_at(&search.value, cursor_char)
    {
        search.value.replace_range(start..end, prefix);
    } else {
        if !search.value.is_empty() && !search.value.ends_with(char::is_whitespace) {
            search.value.push(' ');
        }
        search.value.push_str(prefix);
    }
}

/// Builds a `LayoutJob` combining an optional Lucide icon, label text, and
/// an optional trailing Lucide chevron (so no non-ASCII arrow glyphs are needed).
fn dropdown_job(
    ui: &Ui,
    icon: Option<Icon>,
    text: &str,
    color: egui::Color32,
    chevron: bool,
) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let lucide = egui::FontFamily::Name("lucide".into());
    let has_lucide = ui.fonts_mut(|f| f.families().contains(&lucide));
    let font = egui::TextStyle::Small.resolve(ui.style());
    if let Some(icon) = icon
        && has_lucide
    {
        job.append(
            &char::from(icon).to_string(),
            0.0,
            egui::TextFormat::simple(egui::FontId::new(12.0, lucide.clone()), color),
        );
        job.append(text, 4.0, egui::TextFormat::simple(font, color));
    } else {
        job.append(text, 0.0, egui::TextFormat::simple(font, color));
    }
    if chevron && has_lucide {
        job.append(
            &char::from(Icon::ChevronDown).to_string(),
            3.0,
            egui::TextFormat::simple(egui::FontId::new(11.0, lucide), color),
        );
    }
    job
}

/// Compact one-click filter chips shown in the calm filter strip.
fn quick_filter_pills(
    ui: &mut Ui,
    field_id: egui::Id,
    search: &mut Search,
    tags: &[dirfleet_core::app::TagView],
    out: &mut SearchBarOutput,
) {
    let ctx = ui.ctx().clone();
    let has_kind = search
        .chips
        .iter()
        .any(|c| !c.is_excluded() && matches!(c, Chip::Kind(_)));
    let has_mod = search
        .chips
        .iter()
        .any(|c| !c.is_excluded() && matches!(c, Chip::Modified(_)));
    let has_size = search
        .chips
        .iter()
        .any(|c| !c.is_excluded() && matches!(c, Chip::Size { .. }));
    let has_tag = search
        .chips
        .iter()
        .any(|c| !c.is_excluded() && matches!(c, Chip::Tag(_)));
    let has_content = search
        .chips
        .iter()
        .any(|c| !c.is_excluded() && matches!(c, Chip::Content { .. }));

    let palette = Palette::of(ui);
    let pill = |ui: &Ui, label: &str, active: bool| -> egui::text::LayoutJob {
        let color = if active { palette.accent } else { palette.text };
        dropdown_job(ui, None, label, color, true)
    };

    let type_label = pill(ui, "Type", has_kind);
    ui.menu_button(type_label, |ui| {
        let kinds: Vec<FileKind> = search
            .chips
            .iter()
            .find_map(|c| match c {
                Chip::Kind(k) => Some(k.clone()),
                _ => None,
            })
            .unwrap_or_default();
        for kind in FileKind::ALL {
            let mut on = kinds.contains(&kind);
            if ui.checkbox(&mut on, kind.label()).clicked() {
                out.commit = Some(search.toggle_kind(kind));
            }
        }
    });

    let mod_label = pill(ui, "Modified", has_mod);
    ui.menu_button(mod_label, |ui| {
        let current = Age::ALL
            .into_iter()
            .find(|&age| search.chips.contains(&Chip::Modified(age)));
        for value in Age::ALL {
            if ui
                .add(egui::Button::selectable(current == Some(value), value.label()))
                .clicked()
            {
                let chip = Chip::Modified(value);
                if current == Some(value) {
                    search.chips.retain(|c| *c != chip);
                    out.commit = Some("remove modified filter".to_owned());
                } else {
                    out.commit = search.add_chip(chip);
                }
                ui.close();
            }
        }
    });

    let size_label = pill(ui, "Size", has_size);
    ui.menu_button(size_label, |ui| {
        for (label, cmp, bytes) in [
            ("Under 1 MB", Cmp::Less, 1 << 20),
            ("Over 10 MB", Cmp::Greater, 10 << 20),
            ("Over 100 MB", Cmp::Greater, 100 << 20),
            ("Over 1 GB", Cmp::Greater, 1 << 30),
        ] {
            let chip = Chip::Size { cmp, bytes };
            let on = search.chips.contains(&chip);
            if ui.add(egui::Button::selectable(on, label)).clicked() {
                if on {
                    search.chips.retain(|c| *c != chip);
                    out.commit = Some("remove size filter".to_owned());
                } else {
                    out.commit = search.add_chip(chip);
                }
                ui.close();
            }
        }
        ui.separator();
        if ui.button("Custom size…").clicked() {
            search.chips.push(Chip::Size {
                cmp: Cmp::Greater,
                bytes: 10 << 20,
            });
            chip_input::edit_chip(&ctx, field_id, search.chips.len() - 1, true);
            ui.close();
        }
    });

    if !tags.is_empty() {
        let tag_label = pill(ui, "Tag", has_tag);
        ui.menu_button(tag_label, |ui| {
            for tag in tags {
                let on = search.chips.iter().any(|c| match c {
                    Chip::Tag(n) => n.eq_ignore_ascii_case(&tag.name),
                    _ => false,
                });
                let text = egui::RichText::new(&tag.name)
                    .color(crate::app::tags_ui::tag_color(tag.color));
                if ui.add(egui::Button::selectable(on, text)).clicked() {
                    out.commit = Some(search.toggle_tag(&tag.name));
                    ui.close();
                }
            }
        });
    }

    let contains_label = egui::RichText::new("Contains…")
        .small()
        .color(if has_content { palette.accent } else { palette.text });
    if ui
        .add(egui::Button::new(contains_label).frame(has_content))
        .on_hover_text("Search inside text files (content:)")
        .clicked()
    {
        let existing = search
            .chips
            .iter()
            .position(|c| !c.is_excluded() && matches!(c, Chip::Content { .. }));
        match existing {
            Some(index) => chip_input::edit_chip(&ctx, field_id, index, false),
            None => {
                search.chips.push(Chip::Content {
                    pattern: String::new(),
                    kind: SearchTermType::Plain,
                });
                chip_input::edit_chip(&ctx, field_id, search.chips.len() - 1, true);
            }
        }
    }
}

/// Room the status group (count, Stop/Resume, Save) wants on the right.
const SEARCH_STATUS_WIDTH: f32 = 260.0;

/// Starts a new line of a wrapping row unless `width` is left on this one.
fn wrap_unless_room(ui: &mut Ui, width: f32) {
    if ui.max_rect().right() - ui.cursor().left() < width {
        ui.end_row();
    }
}

/// What the search bar asks the app to do after drawing.
#[derive(Default)]
#[allow(clippy::struct_excessive_bools)]
struct SearchBarOutput {
    /// The tab's search before the widgets drew: what they changed goes to
    /// the core.
    before: Option<Search>,
    /// A change to record for undo now (the core words it).
    commit: Option<String>,
    close: bool,
    /// Esc in the input: the core clears the text, the pills, or closes.
    escape: bool,
    stop: bool,
    resume: bool,
    to_results: bool,
    saved_action: Option<SavedAction>,
    switch_favorites: Option<bool>,
    open_custom_folders: bool,
    save_defaults: bool,
    reset_defaults: bool,
    run_saved: Option<u64>,
    delete_recent: Option<usize>,
    clear_recent: bool,
    text_changed: bool,
    cursor_char: usize,
    field_focused: bool,
    ac_anchor: Option<egui::Rect>,
}

enum SavedAction {
    Save,
    Update,
    Revert,
    Edit(u64),
}

/// The extensions most common among the tab's items, for the extension
/// editor's suggestions and autocomplete.
fn common_extensions(tab: &TabData) -> Vec<String> {
    let mut counts: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    // A sample is plenty for suggestions and keeps huge listings cheap.
    for index in 0..tab.rows.listing.len().min(5000) {
        if tab.rows.listing.is_file(index)
            && let Some((_, ext)) = tab.rows.listing.name(index).rsplit_once('.')
            && !ext.is_empty()
            && ext.len() <= 8
        {
            *counts.entry(ext.to_lowercase()).or_default() += 1;
        }
    }
    let mut common: Vec<(String, usize)> = counts.into_iter().collect();
    common.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    common.into_iter().map(|(ext, _)| ext).collect()
}

/// What the "+ Filter" menu did.
enum FilterAdded {
    /// The search changed; record it with this label.
    Changed(String),
    /// Open the editor of this pill; `true` when it was just added.
    Edit(usize, bool),
}

/// The "+ Filter" menu: adds filters without knowing the syntax. Includes
/// Type, Modified, Opened, Size, Extension, Tag, File contents, Exclude, and
/// Also search a folder.
fn filter_menu(
    ui: &mut Ui,
    search: &mut Search,
    tags: &[dirfleet_core::app::TagView],
) -> Option<FilterAdded> {
    let mut result = None;
    preset_filters(ui, search, &mut result);
    if !tags.is_empty() {
        ui.menu_button("Tag", |ui| {
            for tag in tags {
                let on = search.chips.iter().any(|c| match c {
                    Chip::Tag(n) => n.eq_ignore_ascii_case(&tag.name),
                    _ => false,
                });
                let text = egui::RichText::new(&tag.name)
                    .color(crate::app::tags_ui::tag_color(tag.color));
                if ui.add(egui::Button::selectable(on, text)).clicked() {
                    result = Some(FilterAdded::Changed(search.toggle_tag(&tag.name)));
                    ui.close();
                }
            }
        });
    }
    ui.separator();
    if ui.button("Extension…").clicked() {
        let existing = search
            .chips
            .iter()
            .position(|c| !c.is_excluded() && matches!(c, Chip::Ext(_)));
        result = Some(existing.map_or_else(
            || add_and_edit(search, Chip::Ext(Vec::new())),
            |index| FilterAdded::Edit(index, false),
        ));
        ui.close();
    }
    if ui.button("File contents…").clicked() {
        let existing = search
            .chips
            .iter()
            .position(|c| !c.is_excluded() && matches!(c, Chip::Content { .. }));
        result = Some(existing.map_or_else(
            || {
                add_and_edit(
                    search,
                    Chip::Content {
                        pattern: String::new(),
                        kind: SearchTermType::Plain,
                    },
                )
            },
            |index| FilterAdded::Edit(index, false),
        ));
        ui.close();
    }
    if ui.button("Exclude a word…").clicked() {
        result = Some(add_and_edit(
            search,
            Chip::Name {
                pattern: String::new(),
                kind: SearchTermType::Plain,
                exclude: true,
            },
        ));
        ui.close();
    }
    if ui
        .button("Also search a folder…")
        .on_hover_text("Search another folder together with this one")
        .clicked()
    {
        result = Some(add_and_edit(search, Chip::In(PathBuf::new())));
        ui.close();
    }
    result
}

/// A "+ Filter" submenu of [`Age`] presets for the date chip made by `chip`.
fn age_filter(
    ui: &mut Ui,
    search: &mut Search,
    result: &mut Option<FilterAdded>,
    label: &str,
    chip: fn(Age) -> Chip,
) {
    let current = Age::ALL
        .into_iter()
        .find(|&age| search.chips.contains(&chip(age)));
    ui.menu_button(label, |ui| {
        for value in Age::ALL {
            if ui
                .add(egui::Button::selectable(
                    current == Some(value),
                    value.label(),
                ))
                .clicked()
            {
                let value_chip = chip(value);
                *result = if current == Some(value) {
                    let token = super::search::query::chip_token(&value_chip);
                    search.chips.retain(|chip| *chip != value_chip);
                    Some(FilterAdded::Changed(format!("remove filter {token}")))
                } else {
                    search.add_chip(value_chip).map(FilterAdded::Changed)
                };
                ui.close();
            }
        }
    });
}

/// The Type, Modified, Opened and Size submenus of "+ Filter".
fn preset_filters(ui: &mut Ui, search: &mut Search, result: &mut Option<FilterAdded>) {
    let kinds: Vec<FileKind> = search
        .chips
        .iter()
        .find_map(|chip| match chip {
            Chip::Kind(kinds) => Some(kinds.clone()),
            _ => None,
        })
        .unwrap_or_default();
    ui.menu_button("Type", |ui| {
        for kind in FileKind::ALL {
            let mut on = kinds.contains(&kind);
            if ui.checkbox(&mut on, kind.label()).clicked() {
                *result = Some(FilterAdded::Changed(search.toggle_kind(kind)));
            }
        }
    });
    age_filter(ui, search, result, "Modified", Chip::Modified);
    age_filter(ui, search, result, "Opened", Chip::Opened);
    ui.menu_button("Size", |ui| {
        for (label, cmp, bytes) in [
            ("Under 1 MB", Cmp::Less, 1 << 20),
            ("Over 10 MB", Cmp::Greater, 10 << 20),
            ("Over 100 MB", Cmp::Greater, 100 << 20),
            ("Over 1 GB", Cmp::Greater, 1 << 30),
        ] {
            let chip = Chip::Size { cmp, bytes };
            let on = search.chips.contains(&chip);
            if ui.add(egui::Button::selectable(on, label)).clicked() {
                *result = if on {
                    search.chips.retain(|c| *c != chip);
                    Some(FilterAdded::Changed(format!(
                        "remove filter {}",
                        super::search::query::chip_token(&chip)
                    )))
                } else {
                    search.add_chip(chip).map(FilterAdded::Changed)
                };
                ui.close();
            }
        }
        ui.separator();
        if ui.button("Custom size…").clicked() {
            *result = Some(add_and_edit(
                search,
                Chip::Size {
                    cmp: Cmp::Greater,
                    bytes: 10 << 20,
                },
            ));
            ui.close();
        }
    });
}

/// Adds a pill still to be filled in and asks to open its editor.
fn add_and_edit(search: &mut Search, chip: Chip) -> FilterAdded {
    search.chips.push(chip);
    FilterAdded::Edit(search.chips.len() - 1, true)
}

/// Saved-search controls on the right of the search bar: which saved search
/// is open, whether its query OR scope changed, and Save / Update / Revert.
fn saved_controls(
    ui: &mut Ui,
    search: &Search,
    scope: &super::search::SavedScope,
    saved: &SavedSearches,
    out: &mut SearchBarOutput,
) {
    let current = search.saved_from.and_then(|id| saved.get(id));
    match current {
        Some(item) => {
            let changed = !item.matches_tab(search, scope);
            if changed
                && ui::icon_button(ui, Icon::Undo2, "Revert to the saved version", false).clicked()
            {
                out.saved_action = Some(SavedAction::Revert);
            }
            let save_label = dropdown_job(
                ui,
                None,
                if changed { "Save" } else { "Saved" },
                Palette::of(ui).text,
                changed,
            );
            ui.menu_button(save_label, |ui| {
                if ui
                    .add_enabled(
                        changed,
                        egui::Button::new(format!("Update \"{}\"", item.name)),
                    )
                    .clicked()
                {
                    out.saved_action = Some(SavedAction::Update);
                    ui.close();
                }
                if ui.button("Save as new…").clicked() {
                    out.saved_action = Some(SavedAction::Save);
                    ui.close();
                }
                if ui.button("Edit saved search…").clicked() {
                    out.saved_action = Some(SavedAction::Edit(item.id));
                    ui.close();
                }
            });
            let pill = format!("★ {}{}", item.name, if changed { " •" } else { "" });
            ui.label(egui::RichText::new(pill).strong())
                .on_hover_text(if changed {
                    "Query or scope changed since it was saved"
                } else {
                    "This is a saved search"
                });
        }
        None => {
            if ui
                .button("★ Save")
                .on_hover_text("Save this search (Ctrl+S)")
                .clicked()
            {
                out.saved_action = Some(SavedAction::Save);
            }
        }
    }
}
