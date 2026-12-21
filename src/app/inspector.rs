use super::{
    App,
    assets::Preview,
    commands::{ActionToPerform, TabAction},
    ui::{self, Palette},
};
use crate::app::dock::TabId;
use crate::data::{files::DirEntry, time::TimestampSeconds};
use egui::{Context, Ui, Vec2};
use std::path::PathBuf;

#[derive(Clone, Debug)]
pub struct InspectorView {
    pub tab_id: TabId,
    pub paths: Vec<PathBuf>,
    pub entry: Option<DirEntry>,
}
impl App {
    pub(crate) fn inspector_view(&mut self, _ctx: &Context) -> Option<InspectorView> {
        let tab = self.tabs.get_current_tab()?;
        let entries: Vec<_> = tab
            .selection
            .rows()
            .filter_map(|index| tab.entry_at(index).map(|entry| entry.to_entry()))
            .collect();
        Some(InspectorView {
            tab_id: tab.id,
            paths: entries.iter().map(DirEntry::get_path).collect(),
            entry: if entries.len() == 1 {
                entries.into_iter().next()
            } else {
                None
            },
        })
    }
    #[allow(clippy::too_many_lines)]
    pub(crate) fn inspector_ui(&mut self, ui: &mut Ui) {
        let view = self.inspector_view(ui.ctx());
        let mut events = Vec::new();
        ui.heading("File details");
        ui.separator();
        egui::ScrollArea::vertical()
            .id_salt("inspector_scroll")
            .show(ui, |ui| {
                let Some(view) = view else {
                    ui.weak("Select a file to see its details.");
                    return;
                };
                if view.paths.is_empty() {
                    ui.add_space(24.0);
                    ui.weak("Select a file to see its preview and details.");
                    return;
                }
                if view.paths.len() > 1 {
                    self.selection_summary_ui(ui, view.tab_id, view.paths.len());
                    self.plugin_inspector_ui(ui);
                    return;
                }
                let Some(entry) = view.entry else {
                    return;
                };
                // The core describes the item too, when its tab shows it.
                let core_item = self
                    .tabs
                    .shown_in_core(view.tab_id)
                    .and_then(|tab| tab.inspector.as_ref()?.item.clone())
                    .filter(|item| item.path == entry.full_path_string());
                ui.add_space(8.0);
                let width = ui.available_width();
                let retry = ui::card(ui)
                    .show(ui, |ui| {
                        let target = Vec2::splat((width - 24.0).clamp(96.0, 300.0));
                        let preview = self.assets.request_preview_at_size(
                            ui.ctx(),
                            &entry.entry_ref(),
                            target,
                        );
                        render_preview(ui, &mut self.assets, &entry, preview, target)
                    })
                    .inner;
                if retry {
                    self.tabs
                        .send_to_core(dirfleet_core::app::Event::RetryPreview {
                            path: entry.full_path_string(),
                        });
                }
                ui::section(ui, "Information");
                ui::card(ui).show(ui, |ui| {
                    ui.add(egui::Label::new(egui::RichText::new(&entry.file_name).strong()).wrap());
                    ui.add(egui::Label::new(entry.full_path_string()).wrap())
                        .on_hover_text(entry.full_path_string());
                    ui.separator();
                    detail(
                        ui,
                        "Type",
                        &crate::app::dock::kind_label(&entry.file_name, entry.meta.entry_type),
                    );
                    if entry.meta.entry_type == crate::data::files::EntryType::File {
                        detail(ui, "Size", &format_size(entry.meta.size));
                    } else {
                        folder_size_row(ui, &entry.get_path());
                    }
                    detail(ui, "Created", &format_date(entry.meta.created_at));
                    detail(ui, "Modified", &format_date(entry.meta.modified_at));
                    let record = crate::app::open_history::of_entry(&entry.entry_ref());
                    let opened =
                        crate::app::open_history::last_opened(record, entry.meta.accessed_at);
                    detail(ui, "Opened", &format_date(opened));
                    if let Some(record) = record {
                        let times = if record.count == 1 { "time" } else { "times" };
                        detail(ui, "Opened here", &format!("{} {times}", record.count));
                    }
                    if let Some(item) = &core_item {
                        if !item.dimensions.is_empty() {
                            detail(ui, "Dimensions", &item.dimensions);
                        }
                        if !item.duration.is_empty() {
                            detail(ui, "Duration", &item.duration);
                        }
                    }
                });
                if let Some(checksums) = core_item.as_ref().and_then(|item| {
                    item.checksums
                        .as_ref()
                        .map(|sums| (item.path.clone(), sums))
                }) {
                    let (path, checksums) = checksums;
                    events.extend(checksums_ui(ui, &path, checksums));
                }
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if ui.button("Open").clicked() {
                        if entry.is_file() {
                            ActionToPerform::CoreEvent(Box::new(
                                dirfleet_core::app::Event::OpenSelection {
                                    tab: view.tab_id.number(),
                                },
                            ))
                            .schedule(ui.ctx());
                        } else {
                            TabAction::ChangePaths(crate::app::dock::existing_dir(
                                entry.get_path(),
                            ))
                            .schedule_tab(ui.ctx(), view.tab_id);
                        }
                    }
                    if ui.button("Copy as path").clicked() {
                        ui.ctx().copy_text(entry.full_path_string());
                    }
                });
                self.plugin_inspector_ui(ui);
            });
        for event in events {
            self.tabs.send_to_core(event);
        }
    }
    pub(crate) fn panel_overlays(&mut self, ctx: &Context) {
        if ctx.content_rect().width() >= 800.0 {
            self.tabs.window_mut().sidebar_overlay = false;
        }
        if ctx.content_rect().width() >= 1000.0 {
            self.tabs.window_mut().inspector_overlay = false;
        }
        if self.display_modal.is_some() {
            return;
        }
        if self.tabs.window().sidebar_overlay {
            let modal = egui::Modal::new(egui::Id::unique("sidebar_overlay")).show(ctx, |ui| {
                ui.vertical(|ui| {
                    ui.set_width(260.0);
                    ui.set_max_height(ctx.content_rect().height() - 80.0);
                    if ui.button("Close sidebar").clicked() {
                        self.tabs.window_mut().sidebar_overlay = false;
                    }
                    ui.add_space(8.0);
                    self.locations_ui(ui);
                });
            });
            if modal.should_close() {
                self.tabs.window_mut().sidebar_overlay = false;
            }
        } else if self.tabs.window().inspector_overlay {
            let modal = egui::Modal::new(egui::Id::unique("inspector_overlay")).show(ctx, |ui| {
                ui.vertical(|ui| {
                    ui.set_width(300.0);
                    ui.set_max_height(ctx.content_rect().height() - 80.0);
                    if ui.button("Close inspector").clicked() {
                        self.tabs.window_mut().inspector_overlay = false;
                    }
                    ui.add_space(8.0);
                    self.inspector_ui(ui);
                });
            });
            if modal.should_close() {
                self.tabs.window_mut().inspector_overlay = false;
            }
        }
    }
}

/// Draws the inspector's preview card; returns whether Try Again was clicked
/// on a preview the core could not make.
pub(super) fn render_preview(
    ui: &mut Ui,
    assets: &mut super::assets::AssetManager,
    entry: &DirEntry,
    preview: Preview,
    target: Vec2,
) -> bool {
    let mut retry = false;
    match preview {
        Preview::Ready(texture) => {
            ui.add(
                egui::Image::new(&texture)
                    .maintain_aspect_ratio(true)
                    .max_size(target),
            );
        }
        Preview::Sprite(frame) => {
            let scale = (target.x / frame.cell_size.x)
                .min(target.y / frame.cell_size.y)
                .min(1.0);
            ui.add(
                egui::Image::new(&frame.texture)
                    .uv(frame.uv)
                    .fit_to_exact_size(frame.cell_size * scale),
            );
        }
        Preview::Pending => {
            ui.spinner();
            ui.weak("Loading preview…");
        }
        Preview::Unavailable { reason } => {
            ui.weak("Preview unavailable");
            ui.small(reason);
            retry = ui.button("Try Again").clicked();
        }
        Preview::Fallback => {
            if let Some(texture) = assets.request_entry_texture(&entry.entry_ref()) {
                ui.add(egui::Image::new(&texture).fit_to_exact_size(Vec2::splat(64.0)));
            }
            ui.weak(if entry.is_file() {
                "No preview available"
            } else {
                "Folder"
            });
        }
    }
    retry
}

/// A file's checksums as the core has them: each worked out on request,
/// copied, or compared with a pasted one or a checksum file beside it.
/// Returns the events to send.
fn checksums_ui(
    ui: &mut Ui,
    path: &str,
    checksums: &dirfleet_core::app::ChecksumsView,
) -> Vec<dirfleet_core::app::Event> {
    use dirfleet_core::app::{ChecksumVerdict, Event};
    let mut events = Vec::new();
    ui::section(ui, "Checksums");
    ui::card(ui).show(ui, |ui| {
        for row in &checksums.rows {
            ui.horizontal(|ui| {
                ui.weak(&row.label);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if !row.value.is_empty() {
                        if ui::icon_button(ui, lucide_icons::Icon::Copy, "Copy checksum", false)
                            .clicked()
                        {
                            events.push(Event::CopyChecksum {
                                path: path.to_owned(),
                                algorithm: row.algorithm,
                            });
                        }
                        ui.add(
                            egui::Label::new(egui::RichText::new(&row.value).monospace())
                                .truncate(),
                        )
                        .on_hover_text(&row.value);
                    } else if row.computing {
                        ui.spinner();
                    } else if ui.small_button("Compute").clicked() {
                        events.push(Event::ComputeChecksum {
                            path: path.to_owned(),
                            algorithm: row.algorithm,
                        });
                    }
                });
            });
        }
        if let Some(progress) = checksums.progress {
            ui.horizontal(|ui| {
                ui.add(egui::ProgressBar::new(f32::from(progress) / 1000.0).desired_width(120.0));
                if ui.small_button("Stop").clicked() {
                    events.push(Event::CancelChecksum {
                        path: path.to_owned(),
                    });
                }
            });
        }
        ui.separator();
        let id = egui::Id::unique(("checksum_expected", path));
        let mut expected = ui
            .data(|data| data.get_temp::<String>(id))
            .unwrap_or_else(|| checksums.expected.clone());
        let label = ui.weak("Compare with");
        let field = ui
            .add(ui::text_field(ui, &mut expected).hint_text("Paste a checksum"))
            .labelled_by(label.id);
        if field.changed() {
            events.push(Event::VerifyChecksum {
                path: path.to_owned(),
                expected: expected.clone(),
            });
        }
        ui.data_mut(|data| data.insert_temp(id, expected));
        for sidecar in &checksums.sidecars {
            let name = std::path::Path::new(sidecar).file_name().map_or_else(
                || sidecar.clone(),
                |name| name.to_string_lossy().into_owned(),
            );
            if ui.small_button(format!("Compare with {name}")).clicked() {
                events.push(Event::VerifySidecar {
                    path: path.to_owned(),
                    sidecar: sidecar.clone(),
                });
            }
        }
        if !checksums.message.is_empty() {
            let color = match checksums.verdict {
                ChecksumVerdict::Match => Palette::of(ui).accent,
                ChecksumVerdict::Mismatch | ChecksumVerdict::Unknown => ui.visuals().error_fg_color,
                ChecksumVerdict::None | ChecksumVerdict::Checking => ui.visuals().weak_text_color(),
            };
            ui.colored_label(color, &checksums.message);
        }
    });
    events
}

fn detail(ui: &mut Ui, label: &str, value: &str) {
    ui.vertical(|ui| {
        ui.label(
            egui::RichText::new(label)
                .small()
                .color(Palette::of(ui).text_weak),
        );
        ui.add(egui::Label::new(value).wrap());
    });
    ui.add_space(4.0);
}
pub fn format_date(timestamp: TimestampSeconds) -> String {
    if *timestamp == 0 {
        return "Unavailable".into();
    }
    chrono::DateTime::from_timestamp(i64::from(*timestamp), 0).map_or_else(
        || "Unavailable".into(),
        |date| date.format("%Y-%m-%d %H:%M UTC").to_string(),
    )
}
fn format_size(size: u64) -> String {
    if size < 1024 {
        return format!("{size} bytes");
    }
    let (unit, divisor) = if size < 1024 * 1024 {
        ("KB", 1024.0)
    } else if size < 1024 * 1024 * 1024 {
        ("MB", 1024.0 * 1024.0)
    } else {
        ("GB", 1024.0 * 1024.0 * 1024.0)
    };
    format!("{:.1} {unit}", size as f64 / divisor)
}
/// The result of adding up a folder's size in the background.
type FolderSize = std::sync::Arc<std::sync::Mutex<Option<u64>>>;

/// Disk space the folder takes. Hardlinks count once, or a Cargo `target`
/// reads about twice its real size.
fn folder_disk_size(path: &std::path::Path) -> u64 {
    let cancel = std::sync::atomic::AtomicBool::new(false);
    dirfleet_effects::usage::measure(path, &dirfleet_effects::usage::Options::default(), &cancel)
        .ok()
        .flatten()
        .map_or(0, |usage| usage.bytes)
}

/// "Size" for a folder: computed on request, since walking a large tree is slow.
fn folder_size_row(ui: &mut Ui, path: &std::path::Path) {
    let id = egui::Id::unique(("folder_size", path));
    let state: Option<FolderSize> = ui.data(|d| d.get_temp(id));
    match state {
        None => {
            ui.horizontal(|ui| {
                ui.weak("Size");
                if ui.small_button("Calculate").clicked() {
                    let result: FolderSize = std::sync::Arc::default();
                    let writer = std::sync::Arc::clone(&result);
                    let root = path.to_path_buf();
                    let ctx = ui.ctx().clone();
                    std::thread::spawn(move || {
                        let total = folder_disk_size(&root);
                        if let Ok(mut slot) = writer.lock() {
                            *slot = Some(total);
                        }
                        ctx.request_repaint();
                    });
                    ui.data_mut(|d| d.insert_temp(id, result));
                }
            });
        }
        Some(result) => {
            let total = result.lock().ok().and_then(|slot| *slot);
            match total {
                Some(bytes) => detail(ui, "Size", &format_size(bytes)),
                None => {
                    ui.horizontal(|ui| {
                        ui.weak("Size");
                        ui.spinner();
                    });
                }
            }
        }
    }
}

impl App {
    /// What the inspector shows for several selected items: counts, total
    /// size, a breakdown by type and the actions that work on all of them.
    fn selection_summary_ui(&mut self, ui: &mut Ui, tab_id: TabId, count: usize) {
        use crate::app::keymap::{self, Command};
        use crate::app::search::filter::kind_of;
        use crate::data::files::EntryType;
        let Some(tab) = self.tabs.get_tab_by_id(tab_id) else {
            return;
        };
        let mut folders = 0;
        let mut bytes = 0_u64;
        let mut kinds = std::collections::BTreeMap::<&'static str, usize>::new();
        for row in tab.selection.rows() {
            let Some(&index) = tab.rows.order.get(row) else {
                continue;
            };
            let meta = tab.rows.listing.meta(index as usize);
            let is_dir = meta.entry_type == EntryType::Directory;
            if is_dir {
                folders += 1;
            } else if meta.entry_type == EntryType::File {
                bytes += meta.size;
            }
            let kind = kind_of(tab.rows.listing.name(index as usize), is_dir)
                .map_or("Other", crate::app::search::FileKind::label);
            *kinds.entry(kind).or_default() += 1;
        }
        ui::section(ui, "Selection");
        ui::card(ui).show(ui, |ui| {
            ui.strong(format!("{count} items selected"));
            ui.label(format!("{} folders, {} files", folders, count - folders));
            if bytes > 0 {
                ui.label(format!(
                    "Files total {}",
                    egui_mev_core::format::format_bytes(bytes)
                ));
            }
            ui.add_space(4.0);
            for (kind, n) in &kinds {
                ui.weak(format!("{kind}: {n}"));
            }
        });
        ui::section(ui, "Actions");
        ui.horizontal_wrapped(|ui| {
            for command in [
                Command::Copy,
                Command::Cut,
                Command::Duplicate,
                Command::Rename,
                Command::Delete,
            ] {
                if ui
                    .button(command.label())
                    .on_hover_text(keymap::tooltip(ui.ctx(), command))
                    .clicked()
                {
                    crate::app::commands::ActionToPerform::RunCommand(command).schedule(ui.ctx());
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Calculate shows the disk use, with a hardlinked file counted once.
    #[cfg(unix)]
    #[test]
    fn folder_size_row_counts_hardlinks_once() {
        use egui_kittest::kittest::Queryable as _;
        let dir = std::env::temp_dir().join(format!("dirfleet_inspector_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("creates");
        std::fs::write(dir.join("a.bin"), vec![1u8; 4 << 20]).expect("writes");
        let single = folder_disk_size(&dir);
        std::fs::hard_link(dir.join("a.bin"), dir.join("b.bin")).expect("links");
        let linked = folder_disk_size(&dir);
        assert!(linked < single + (1 << 20), "{single} {linked}");
        assert!(linked >= 4 << 20, "{linked}");

        let path = dir.clone();
        let mut harness = egui_kittest::Harness::new_ui(move |ui| folder_size_row(ui, &path));
        harness.run_steps(2);
        harness.get_by_label("Calculate").click();
        let text = format_size(linked);
        for _ in 0..500 {
            harness.step();
            if harness.query_by_label(&text).is_some() {
                let _ = std::fs::remove_dir_all(&dir);
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("never showed {text}");
    }
    #[test]
    fn absent_dates_are_not_shown_as_epoch() {
        assert_eq!(format_date(TimestampSeconds::default()), "Unavailable");
    }
    #[test]
    fn size_is_readable() {
        assert_eq!(format_size(512), "512 bytes");
        assert_eq!(format_size(2048), "2.0 KB");
    }

    #[test]
    fn the_inspector_shows_the_core_s_checksums_of_the_selected_file() {
        use dirfleet_core::app::{Algorithm, Event};
        let _guard = egui_mev_test::snapshot_lock();
        let folder =
            std::env::temp_dir().join(format!("dirfleet_egui_checksums_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).expect("creates");
        std::fs::write(folder.join("a.txt"), "abc").expect("writes");
        image::RgbImage::new(3, 2)
            .save(folder.join("dot.png"))
            .expect("writes a picture");
        let mut app = App {
            tabs: crate::app::dock::Workspace::from_tabs(vec![
                crate::app::dock::TabData::from_path(&folder),
            ]),
            ..Default::default()
        };
        app.settings.inspector_visible = true;
        let ctx = Context::default();
        let path = folder.join("a.txt").to_string_lossy().into_owned();
        let item = |app: &App| {
            let id = app.tabs.window().tab_ids().next()?;
            app.tabs
                .shown_in_core(id)?
                .inspector
                .as_ref()?
                .item
                .clone()
                .filter(|item| item.path == path)
        };
        let run = |app: &mut App, what: &str, done: &dyn Fn(&mut App) -> bool| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
            while !done(app) {
                assert!(std::time::Instant::now() < deadline, "never {what}");
                std::thread::sleep(std::time::Duration::from_millis(5));
                app.drain_command_queue(&ctx);
            }
        };
        run(&mut app, "listed", &|app| {
            app.tabs
                .get_current_tab()
                .is_some_and(|tab| tab.rows.order.len() == 2)
        });
        let row_of = |app: &mut App, name: &str| {
            let tab = app.tabs.get_current_tab().expect("tab");
            (0..2).find(|&row| tab.entry_at(row).is_some_and(|e| e.file_name == name))
        };
        let txt = row_of(&mut app, "a.txt");
        let id = app.tabs.get_current_index().expect("tab");
        app.tabs.select_rows(id, txt);
        run(&mut app, "described", &|app| item(app).is_some());
        assert!(item(&app).expect("item").checksums.is_some());

        app.tabs.send_to_core(Event::ComputeChecksum {
            path: path.clone(),
            algorithm: Algorithm::Sha256,
        });
        let sha256 = |app: &App| {
            item(app)
                .and_then(|item| item.checksums)
                .and_then(|sums| {
                    sums.rows
                        .into_iter()
                        .find(|row| row.algorithm == Algorithm::Sha256)
                })
                .map(|row| row.value)
                .unwrap_or_default()
        };
        run(&mut app, "hashed", &|app| !sha256(app).is_empty());
        assert_eq!(
            sha256(&app),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );

        // A picture's size, as the core read it.
        let png = row_of(&mut app, "dot.png");
        let id = app.tabs.get_current_index().expect("tab");
        app.tabs.select_rows(id, png);
        let png_path = folder.join("dot.png").to_string_lossy().into_owned();
        run(&mut app, "measured", &|app| {
            let id = app.tabs.get_current_index();
            id.and_then(|id| app.tabs.shown_in_core(id)?.inspector.as_ref()?.item.clone())
                .is_some_and(|item| item.path == png_path && item.dimensions == "3 × 2")
        });
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn the_checksums_section_asks_the_core_for_what_is_clicked() {
        use dirfleet_core::app::{Algorithm, ChecksumRow, ChecksumVerdict, ChecksumsView, Event};
        use egui_kittest::{Harness, kittest::Queryable as _};
        let row = |algorithm, value: &str| ChecksumRow {
            algorithm,
            label: format!("{algorithm:?}"),
            value: value.into(),
            computing: false,
        };
        let view = ChecksumsView {
            rows: vec![row(Algorithm::Md5, ""), row(Algorithm::Sha1, "a9993e")],
            progress: None,
            expected: String::new(),
            verdict: ChecksumVerdict::None,
            message: String::new(),
            sidecars: vec!["/x/SHA1SUMS".into()],
        };
        let sent = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let into = std::rc::Rc::clone(&sent);
        let mut harness = Harness::builder().build_ui(move |ui| {
            crate::app::ui::configure_test(ui.ctx(), false);
            into.borrow_mut()
                .extend(checksums_ui(ui, "/x/a.txt", &view));
        });
        harness.get_by_label("Compute").click();
        harness.run();
        harness.get_by_label("Copy checksum").click();
        harness.run();
        harness.get_by_label("Compare with SHA1SUMS").click();
        harness.run();
        let field = || (egui::accesskit::Role::TextInput, "Compare with");
        harness.get_by_role_and_label(field().0, field().1).click();
        harness.run();
        harness
            .get_by_role_and_label(field().0, field().1)
            .type_text("a9993e");
        harness.run();
        let path = || "/x/a.txt".to_owned();
        assert_eq!(
            *sent.borrow(),
            [
                Event::ComputeChecksum {
                    path: path(),
                    algorithm: Algorithm::Md5
                },
                Event::CopyChecksum {
                    path: path(),
                    algorithm: Algorithm::Sha1
                },
                Event::VerifySidecar {
                    path: path(),
                    sidecar: "/x/SHA1SUMS".into()
                },
                Event::VerifyChecksum {
                    path: path(),
                    expected: "a9993e".into()
                },
            ]
        );
    }
}
