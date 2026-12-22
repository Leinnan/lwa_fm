//! Live autocomplete & quick switcher popup anchored below the unified
//! search bar: recent searches, saved searches, syntax keys, extensions,
//! kinds, ages, sizes, colored tags, and folder quick picks.

use crate::app::search::{Age, Chip, Cmp, FileKind, SavedSearch, Search, SearchTermType, query};
use crate::app::tags_ui::tag_color;
use crate::app::ui::{self, Palette};
use dirfleet_core::app::{RecentSearchView, TagView};
use egui::{Color32, Context, Id, Key, Modifiers, Order, Rect, Sense, Stroke, StrokeKind, vec2};
use lucide_icons::Icon;
use std::path::PathBuf;

/// What choosing an autocomplete row asks the search bar to do.
#[derive(Debug, Clone)]
pub enum AutocompleteAction {
    /// Insert or replace the active token with a filter key prefix (e.g. `ext:`).
    InsertPrefix(String),
    /// Replace the active token with a completed chip (and clear the token text).
    AddChip {
        replace: (usize, usize),
        chip: Chip,
    },
    /// Run a saved search by id.
    RunSaved(u64),
    /// Run a recent search entry.
    RunRecent(RecentSearchView),
    /// Delete a recent search by index.
    DeleteRecent(usize),
    /// Clear all recent searches.
    ClearRecent,
}

#[derive(Clone)]
struct Suggestion {
    section: &'static str,
    icon: Icon,
    icon_color: Option<Color32>,
    label: String,
    detail: String,
    action: AutocompleteAction,
    delete_recent: Option<usize>,
}

/// Inputs gathered for the autocomplete popup.
pub struct AutocompleteInput<'a> {
    pub search: &'a Search,
    pub cursor_char: usize,
    pub recent: &'a [RecentSearchView],
    pub saved: &'a [SavedSearch],
    pub extensions: &'a [String],
    pub tags: &'a [TagView],
    pub folders: &'a [(String, PathBuf)],
}

const FILTER_KEYS: &[(&str, Icon, &str)] = &[
    ("ext:", Icon::FileType, "File extension — e.g. ext:pdf,docx"),
    ("kind:", Icon::Shapes, "Type — folder, image, video, doc…"),
    ("size:", Icon::HardDrive, "Size — e.g. size:>10mb"),
    ("modified:", Icon::Calendar, "Modified — today, week, month, year"),
    ("opened:", Icon::Clock, "Opened — today, week, month, year"),
    ("tag:", Icon::Tag, "Item tag — e.g. tag:work"),
    ("content:", Icon::FileText, "Inside text files (press Enter)"),
    ("in:", Icon::FolderSearch, "Also search another folder"),
];

/// Builds suggestions for the current text and caret position.
fn build_suggestions(input: &AutocompleteInput<'_>) -> Vec<Suggestion> {
    let mut out = Vec::new();
    let text = &input.search.value;

    // Empty input: quick switcher (Recent searches, Saved searches, Filter starters).
    if text.trim().is_empty() {
        for (idx, item) in input.recent.iter().take(5).enumerate() {
            let mut detail = String::new();
            if item.favorites {
                detail.push_str("Favorites");
            }
            if item.depth > 1 {
                if !detail.is_empty() {
                    detail.push_str(" · ");
                }
                detail.push_str(&crate::app::search::depth_short_label(item.depth as usize));
            }
            out.push(Suggestion {
                section: "Recent searches",
                icon: Icon::History,
                icon_color: None,
                label: item.query.clone(),
                detail,
                action: AutocompleteAction::RunRecent(item.clone()),
                delete_recent: Some(idx),
            });
        }
        for saved in input.saved.iter().take(6) {
            out.push(Suggestion {
                section: "Saved searches",
                icon: Icon::Star,
                icon_color: None,
                label: saved.name.clone(),
                detail: saved.summary(),
                action: AutocompleteAction::RunSaved(saved.id),
                delete_recent: None,
            });
        }
        for &(key, icon, detail) in FILTER_KEYS.iter().take(6) {
            out.push(Suggestion {
                section: "Filters",
                icon,
                icon_color: None,
                label: key.to_owned(),
                detail: detail.to_owned(),
                action: AutocompleteAction::InsertPrefix(key.to_owned()),
                delete_recent: None,
            });
        }
        return out;
    }

    // Active token under caret.
    let Some((start, end, token)) = query::active_token_at(text, input.cursor_char) else {
        return out;
    };
    let replace = (start, end);
    if let Some((raw_key, raw_val)) = token.split_once(':') {
        let (negated, key_str) = match raw_key.strip_prefix('-').or_else(|| raw_key.strip_prefix('!'))
        {
            Some(rest) => (true, rest),
            None => (false, raw_key),
        };
        let prefix = if negated { "-" } else { "" };
        let key = key_str.to_ascii_lowercase();
        let val = raw_val.trim_start_matches('"').to_ascii_lowercase();
        let wrap = |chip: Chip| if negated { chip.negated() } else { chip };
        let desc = |normal: String, exc: String| if negated { exc } else { normal };
        match key.as_str() {
            "ext" => {
                for ext in input
                    .extensions
                    .iter()
                    .filter(|e| val.is_empty() || e.to_ascii_lowercase().starts_with(&val))
                    .take(8)
                {
                    out.push(Suggestion {
                        section: if negated {
                            "Exclude extensions"
                        } else {
                            "Extensions here"
                        },
                        icon: if negated { Icon::Ban } else { Icon::FileType },
                        icon_color: None,
                        label: format!("{prefix}ext:{ext}"),
                        detail: desc(format!(".{ext} files"), format!("Exclude .{ext} files")),
                        action: AutocompleteAction::AddChip {
                            replace,
                            chip: wrap(Chip::Ext(vec![ext.clone()])),
                        },
                        delete_recent: None,
                    });
                }
            }
            "kind" | "type" => {
                for kind in FileKind::ALL {
                    let kw = kind.keyword();
                    if val.is_empty()
                        || kw.starts_with(&val)
                        || kind.label().to_ascii_lowercase().starts_with(&val)
                    {
                        out.push(Suggestion {
                            section: if negated {
                                "Exclude file type"
                            } else {
                                "File type"
                            },
                            icon: if negated { Icon::Ban } else { Icon::Shapes },
                            icon_color: None,
                            label: format!("{prefix}kind:{kw}"),
                            detail: desc(
                                kind.label().to_owned(),
                                format!("Exclude {}", kind.label()),
                            ),
                            action: AutocompleteAction::AddChip {
                                replace,
                                chip: wrap(Chip::Kind(vec![kind])),
                            },
                            delete_recent: None,
                        });
                    }
                }
            }
            "modified" | "date" => {
                for age in Age::ALL {
                    if val.is_empty() || age.keyword().starts_with(&val) {
                        out.push(Suggestion {
                            section: if negated {
                                "Exclude modified"
                            } else {
                                "Modified"
                            },
                            icon: if negated { Icon::Ban } else { Icon::Calendar },
                            icon_color: None,
                            label: format!("{prefix}modified:{}", age.keyword()),
                            detail: desc(
                                age.label().to_owned(),
                                format!("Not {}", age.label().to_lowercase()),
                            ),
                            action: AutocompleteAction::AddChip {
                                replace,
                                chip: wrap(Chip::Modified(age)),
                            },
                            delete_recent: None,
                        });
                    }
                }
            }
            "opened" => {
                for age in Age::ALL {
                    if val.is_empty() || age.keyword().starts_with(&val) {
                        out.push(Suggestion {
                            section: if negated {
                                "Exclude opened"
                            } else {
                                "Opened"
                            },
                            icon: if negated { Icon::Ban } else { Icon::Clock },
                            icon_color: None,
                            label: format!("{prefix}opened:{}", age.keyword()),
                            detail: desc(
                                age.label().to_owned(),
                                format!("Not {}", age.label().to_lowercase()),
                            ),
                            action: AutocompleteAction::AddChip {
                                replace,
                                chip: wrap(Chip::Opened(age)),
                            },
                            delete_recent: None,
                        });
                    }
                }
            }
            "size" => {
                for (tok, d, cmp, bytes) in [
                    ("size:<1mb", "Under 1 MB", Cmp::Less, 1 << 20),
                    ("size:<100kb", "Under 100 KB", Cmp::Less, 100 << 10),
                    ("size:>1mb", "Over 1 MB", Cmp::Greater, 1 << 20),
                    ("size:>10mb", "Over 10 MB", Cmp::Greater, 10 << 20),
                    ("size:>100mb", "Over 100 MB", Cmp::Greater, 100 << 20),
                    ("size:>1gb", "Over 1 GB", Cmp::Greater, 1 << 30),
                ] {
                    if val.is_empty() || tok.ends_with(&val) || tok.contains(&val) {
                        out.push(Suggestion {
                            section: if negated { "Exclude size" } else { "Size" },
                            icon: if negated { Icon::Ban } else { Icon::HardDrive },
                            icon_color: None,
                            label: format!("{prefix}{tok}"),
                            detail: desc(d.to_owned(), format!("Not {d}")),
                            action: AutocompleteAction::AddChip {
                                replace,
                                chip: wrap(Chip::Size { cmp, bytes }),
                            },
                            delete_recent: None,
                        });
                    }
                }
            }
            "tag" => {
                for tag in input
                    .tags
                    .iter()
                    .filter(|t| val.is_empty() || t.name.to_ascii_lowercase().contains(&val))
                    .take(8)
                {
                    out.push(Suggestion {
                        section: if negated { "Exclude tags" } else { "Tags" },
                        icon: if negated { Icon::Ban } else { Icon::Tag },
                        icon_color: if negated {
                            None
                        } else {
                            Some(tag_color(tag.color))
                        },
                        label: format!("{prefix}tag:{}", tag.name),
                        detail: desc("Filter by tag".to_owned(), "Exclude tag".to_owned()),
                        action: AutocompleteAction::AddChip {
                            replace,
                            chip: wrap(Chip::Tag(tag.name.clone())),
                        },
                        delete_recent: None,
                    });
                }
            }
            "in" if !negated => {
                for (label, path) in input
                    .folders
                    .iter()
                    .filter(|(l, p)| {
                        val.is_empty()
                            || l.to_ascii_lowercase().contains(&val)
                            || p.display().to_string().to_ascii_lowercase().contains(&val)
                    })
                    .take(6)
                {
                    out.push(Suggestion {
                        section: "Folders",
                        icon: Icon::FolderSearch,
                        icon_color: None,
                        label: format!("in:{label}"),
                        detail: path.display().to_string(),
                        action: AutocompleteAction::AddChip {
                            replace,
                            chip: Chip::In(path.clone()),
                        },
                        delete_recent: None,
                    });
                }
            }
            "content" | "text" => {
                let pat = raw_val.trim_matches('"');
                if !pat.is_empty() {
                    let (pattern, kind) =
                        if pat.len() > 2 && pat.starts_with('/') && pat.ends_with('/') {
                            (&pat[1..pat.len() - 1], SearchTermType::Regex)
                        } else {
                            (pat, SearchTermType::Plain)
                        };
                    out.push(Suggestion {
                        section: if negated {
                            "Exclude file contents"
                        } else {
                            "Search inside files"
                        },
                        icon: if negated { Icon::Ban } else { Icon::FileText },
                        icon_color: None,
                        label: format!("{prefix}content:{pat}"),
                        detail: desc(
                            "Press Enter to scan text files (up to 64 MB)".to_owned(),
                            "Exclude files containing this text (press Enter)".to_owned(),
                        ),
                        action: AutocompleteAction::AddChip {
                            replace,
                            chip: wrap(Chip::Content {
                                pattern: pattern.to_owned(),
                                kind,
                            }),
                        },
                        delete_recent: None,
                    });
                }
            }
            _ => {}
        }
        return out;
    }

    // Plain prefix matching a filter keyword (e.g. `mo` -> `modified:`).
    let lower = token.to_ascii_lowercase();
    if lower.len() >= 1 && !lower.starts_with('-') && !lower.starts_with('/') {
        for &(key, icon, detail) in FILTER_KEYS {
            if key.starts_with(&lower) && key != lower {
                out.push(Suggestion {
                    section: "Filter syntax",
                    icon,
                    icon_color: None,
                    label: key.to_owned(),
                    detail: detail.to_owned(),
                    action: AutocompleteAction::InsertPrefix(key.to_owned()),
                    delete_recent: None,
                });
            }
        }
    }
    out
}

/// Returns whether the autocomplete popup currently has a highlighted row
/// (meaning Up/Down/Tab/Enter should go to the popup instead of pills/results).
pub fn has_selection(ctx: &Context, field_id: Id) -> bool {
    ctx.data(|d| d.get_temp::<Option<usize>>(field_id.with("ac_sel")))
        .flatten()
        .is_some()
}

/// Returns whether the autocomplete popup is currently open for `field_id`.
pub fn is_open(ctx: &Context, field_id: Id) -> bool {
    ctx.data(|d| d.get_temp::<bool>(field_id.with("ac_open")))
        .unwrap_or(false)
}

/// Draws the autocomplete popup and handles Up/Down/Tab/Enter/Escape.
/// Returns a chosen action if the user accepted one.
#[allow(clippy::too_many_lines)]
pub fn show(
    ctx: &Context,
    field_id: Id,
    anchor: Rect,
    focused: bool,
    text_changed: bool,
    input: &AutocompleteInput<'_>,
) -> Option<AutocompleteAction> {
    let dismissed_id = field_id.with("ac_dismissed");
    let open_id = field_id.with("ac_open");
    let sel_id = field_id.with("ac_sel");

    if text_changed {
        ctx.data_mut(|d| d.insert_temp(dismissed_id, false));
    }
    if !focused {
        // Keep open for one click frame so clicking a suggestion lands.
        let pointer_down = ctx.input(|i| i.pointer.any_pressed() || i.pointer.any_released());
        if !pointer_down {
            ctx.data_mut(|d| {
                d.insert_temp(open_id, false);
                d.remove::<Option<usize>>(sel_id);
            });
            return None;
        }
    }
    let dismissed = ctx
        .data(|d| d.get_temp::<bool>(dismissed_id))
        .unwrap_or(false);
    if dismissed {
        ctx.data_mut(|d| d.insert_temp(open_id, false));
        return None;
    }

    let suggestions = build_suggestions(input);
    if suggestions.is_empty() {
        ctx.data_mut(|d| {
            d.insert_temp(open_id, false);
            d.remove::<Option<usize>>(sel_id);
        });
        return None;
    }

    let mut sel: Option<usize> = ctx
        .data(|d| d.get_temp::<Option<usize>>(sel_id))
        .flatten()
        .filter(|&i| i < suggestions.len());
    let mut chosen: Option<AutocompleteAction> = None;

    // Keyboard navigation when the text input has focus.
    if focused {
        ctx.input_mut(|i| {
            if i.consume_key(Modifiers::NONE, Key::ArrowDown) {
                sel = Some(sel.map_or(0, |s| (s + 1).min(suggestions.len() - 1)));
            } else if sel.is_some() && i.consume_key(Modifiers::NONE, Key::ArrowUp) {
                sel = sel.and_then(|s| s.checked_sub(1));
            } else if let Some(idx) = sel
                && (i.consume_key(Modifiers::NONE, Key::Tab)
                    || i.consume_key(Modifiers::NONE, Key::Enter))
            {
                chosen = Some(suggestions[idx].action.clone());
            } else if sel.is_some() && i.consume_key(Modifiers::NONE, Key::Escape) {
                ctx.data_mut(|d| d.insert_temp(dismissed_id, true));
            }
        });
    }

    // Re-check dismissed after Escape.
    if ctx
        .data(|d| d.get_temp::<bool>(dismissed_id))
        .unwrap_or(false)
    {
        ctx.data_mut(|d| {
            d.insert_temp(open_id, false);
            d.remove::<Option<usize>>(sel_id);
        });
        return chosen;
    }

    ctx.data_mut(|d| {
        d.insert_temp(open_id, true);
        d.insert_temp(sel_id, sel);
    });

    let width = anchor.width().clamp(300.0, 520.0);
    let pos = egui::pos2(anchor.left(), anchor.bottom() + 4.0);
    let mut clear_recent = false;
    let mut clicked_delete: Option<usize> = None;
    let has_recent = !input.recent.is_empty() && input.search.value.trim().is_empty();

    egui::Area::new(field_id.with("ac_area"))
        .order(Order::Foreground)
        .fixed_pos(pos)
        .show(ctx, |ui| {
            let palette = Palette::of(ui);
            egui::Frame::popup(ui.style())
                .inner_margin(egui::Margin::symmetric(6, 6))
                .stroke(Stroke::new(1.0, palette.border))
                .show(ui, |ui| {
                    ui.set_width(width);
                    egui::ScrollArea::vertical()
                        .max_height(320.0)
                        .show(ui, |ui| {
                            let mut last_section = "";
                            for (idx, item) in suggestions.iter().enumerate() {
                                if item.section != last_section {
                                    if !last_section.is_empty() {
                                        ui.add_space(4.0);
                                    }
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            egui::RichText::new(item.section.to_uppercase())
                                                .small()
                                                .strong()
                                                .color(palette.text_weak),
                                        );
                                        if item.section == "Recent searches" && has_recent {
                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    if ui.small_button("Clear").clicked() {
                                                        clear_recent = true;
                                                    }
                                                },
                                            );
                                        }
                                    });
                                    last_section = item.section;
                                }
                                let selected = sel == Some(idx);
                                let row_h = 26.0;
                                let (rect, resp) = ui.allocate_exact_size(
                                    vec2(ui.available_width(), row_h),
                                    Sense::click(),
                                );
                                if selected || resp.hovered() {
                                    let fill = if selected {
                                        palette.accent.gamma_multiply(0.22)
                                    } else {
                                        palette.text.gamma_multiply(0.06)
                                    };
                                    ui.painter().rect_filled(
                                        rect,
                                        ui::control_radius(ui),
                                        fill,
                                    );
                                    if selected {
                                        ui.painter().rect_stroke(
                                            rect,
                                            ui::control_radius(ui),
                                            Stroke::new(1.0, palette.accent.gamma_multiply(0.6)),
                                            StrokeKind::Inside,
                                        );
                                    }
                                }
                                let icon_color = item.icon_color.unwrap_or(palette.text_weak);
                                let mut row_ui = ui.new_child(
                                    egui::UiBuilder::new()
                                        .max_rect(rect.shrink2(vec2(6.0, 0.0)))
                                        .layout(egui::Layout::left_to_right(egui::Align::Center)),
                                );
                                row_ui.label(ui::glyph(item.icon).size(13.0).color(icon_color));
                                row_ui.add_space(4.0);
                                row_ui.label(
                                    egui::RichText::new(&item.label)
                                        .strong()
                                        .color(palette.text),
                                );
                                if !item.detail.is_empty() {
                                    row_ui.add_space(6.0);
                                    row_ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(&item.detail)
                                                .small()
                                                .color(palette.text_weak),
                                        )
                                        .truncate(),
                                    );
                                }
                                if let Some(del_idx) = item.delete_recent
                                    && resp.hovered()
                                {
                                    let del_rect = Rect::from_min_max(
                                        egui::pos2(rect.right() - row_h, rect.top()),
                                        rect.max,
                                    );
                                    let del = ui.interact(
                                        del_rect,
                                        field_id.with(("ac_del", del_idx)),
                                        Sense::click(),
                                    );
                                    ui.painter().text(
                                        del_rect.center(),
                                        egui::Align2::CENTER_CENTER,
                                        char::from(Icon::X),
                                        egui::FontId::new(
                                            11.0,
                                            egui::FontFamily::Name("lucide".into()),
                                        ),
                                        if del.hovered() {
                                            palette.text
                                        } else {
                                            palette.text_weak
                                        },
                                    );
                                    if del.clicked() {
                                        clicked_delete = Some(del_idx);
                                    } else if resp.clicked() {
                                        chosen = Some(item.action.clone());
                                    }
                                } else if resp.clicked() {
                                    chosen = Some(item.action.clone());
                                }
                            }
                            ui.add_space(4.0);
                            ui.label(
                                egui::RichText::new("Up/Down navigate · Tab/Enter accept · Esc dismiss")
                                    .small()
                                    .color(palette.text_weak),
                            );
                        });
                });
        });

    if clear_recent {
        return Some(AutocompleteAction::ClearRecent);
    }
    if let Some(del) = clicked_delete {
        return Some(AutocompleteAction::DeleteRecent(del));
    }
    if chosen.is_some() {
        ctx.data_mut(|d| d.remove::<Option<usize>>(sel_id));
    }
    chosen
}
