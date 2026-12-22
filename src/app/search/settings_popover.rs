//! Dedicated Search Settings popover (`⚙`) inside the unified search bar:
//! match case, all/any words, subfolder depth (including Unlimited),
//! `.gitignore` skip toggle, persistent defaults, and collapsible syntax help.

use crate::app::search::{MatchMode, Search, UNLIMITED_DEPTH, depth_label, query};
use crate::app::ui::Palette;
use dirfleet_core::app::Settings;
use egui::{Id, Ui};

/// Output flags emitted by the settings popover.
#[derive(Default)]
pub struct SettingsPopoverOutput {
    pub commit: Option<String>,
    pub save_defaults: bool,
    pub reset_defaults: bool,
    pub switch_favorites: Option<bool>,
    pub open_custom_folders: bool,
}

const DEPTH_PRESETS: &[(usize, &str)] = &[
    (1, "Off"),
    (2, "2"),
    (3, "3"),
    (4, "4"),
    (6, "6"),
    (10, "10"),
    (UNLIMITED_DEPTH, "All"),
];

/// Draws the contents of the Search Settings popover.
pub fn show(
    ui: &mut Ui,
    id: Id,
    search: &mut Search,
    settings: &Settings,
    favorites_scope: bool,
    has_favorites: bool,
) -> SettingsPopoverOutput {
    let mut out = SettingsPopoverOutput::default();
    let palette = Palette::of(ui);
    ui.set_width(300.0);

    ui.strong("Search settings");
    ui.add_space(6.0);

    // ── Matching ────────────────────────────────────────────────────────
    ui.label(
        egui::RichText::new("MATCHING")
            .small()
            .strong()
            .color(palette.text_weak),
    );
    ui.add_space(2.0);
    if ui
        .checkbox(&mut search.case_sensitive, "Match case (Alt+C)")
        .changed()
    {
        out.commit = Some("match case".to_owned());
    }
    if ui
        .checkbox(&mut search.invert, "Invert filter (Alt+I)")
        .on_hover_text("Show files and folders that do not match the query")
        .changed()
    {
        out.commit = Some(if search.invert {
            "invert filter".to_owned()
        } else {
            "match filter".to_owned()
        });
    }
    ui.horizontal(|ui| {
        ui.weak("Words:");
        let before = search.match_mode;
        ui.selectable_value(&mut search.match_mode, MatchMode::All, "Match all");
        ui.selectable_value(&mut search.match_mode, MatchMode::Any, "Match any");
        if search.match_mode != before {
            out.commit = Some("match mode".to_owned());
        }
    });

    ui.add_space(6.0);
    ui.separator();
    ui.add_space(4.0);

    // ── Subfolders & depth ──────────────────────────────────────────────
    ui.label(
        egui::RichText::new("SUBFOLDERS & DEPTH")
            .small()
            .strong()
            .color(palette.text_weak),
    );
    ui.add_space(2.0);
    let mut deep = search.depth > 1;
    if ui.checkbox(&mut deep, "Include subfolders").changed() {
        search.depth = if deep {
            settings.search_last_deep_depth.max(2) as usize
        } else {
            1
        };
        out.commit = Some("search subfolders".to_owned());
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        for &(depth, label) in DEPTH_PRESETS {
            let selected = if depth == 1 {
                search.depth <= 1
            } else if depth >= UNLIMITED_DEPTH {
                search.depth >= UNLIMITED_DEPTH
            } else {
                search.depth == depth
            };
            let tip = depth_label(depth);
            if ui
                .selectable_label(selected, label)
                .on_hover_text(tip)
                .clicked()
                && !selected
            {
                search.depth = depth;
                out.commit = Some("search depth".to_owned());
            }
        }
    });
    ui.weak(depth_label(search.depth));
    if ui
        .checkbox(&mut search.skip_ignored, "Skip .gitignore'd & .git folders")
        .on_hover_text("Applies when searching subfolders")
        .changed()
    {
        out.commit = Some("skip ignored".to_owned());
    }

    ui.add_space(6.0);
    ui.separator();
    ui.add_space(4.0);

    // ── Scope quick switcher ────────────────────────────────────────────
    ui.label(
        egui::RichText::new("SEARCH IN")
            .small()
            .strong()
            .color(palette.text_weak),
    );
    ui.add_space(2.0);
    ui.horizontal_wrapped(|ui| {
        if ui
            .selectable_label(!favorites_scope, "This folder")
            .clicked()
            && favorites_scope
        {
            out.switch_favorites = Some(false);
        }
        ui.add_enabled_ui(has_favorites, |ui| {
            if ui
                .selectable_label(favorites_scope, "Favorites")
                .on_hover_text(if has_favorites {
                    "Search all favorite folders"
                } else {
                    "Add a folder to Favorites first"
                })
                .clicked()
                && !favorites_scope
            {
                out.switch_favorites = Some(true);
            }
        });
        if ui.button("Custom…").clicked() {
            out.open_custom_folders = true;
            ui.close();
        }
    });

    ui.add_space(6.0);
    ui.separator();
    ui.add_space(4.0);

    // ── Defaults ────────────────────────────────────────────────────────
    ui.horizontal(|ui| {
        if ui
            .small_button("Use as default")
            .on_hover_text("Remember these options for new searches")
            .clicked()
        {
            out.save_defaults = true;
        }
        if ui
            .small_button("Reset defaults")
            .on_hover_text("Restore default search options")
            .clicked()
        {
            out.reset_defaults = true;
        }
    });

    // ── Collapsible syntax cheat sheet ──────────────────────────────────
    ui.add_space(4.0);
    egui::CollapsingHeader::new("Query syntax reference")
        .id_salt(id.with("syntax_ref"))
        .default_open(false)
        .show(ui, |ui| {
            egui::Grid::new(id.with("syntax_grid"))
                .num_columns(2)
                .striped(true)
                .show(ui, |ui| {
                    for (example, meaning) in query::HELP {
                        ui.monospace(*example);
                        ui.label(*meaning);
                        ui.end_row();
                    }
                });
        });

    out
}
