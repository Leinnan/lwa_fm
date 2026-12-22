use super::*;
use super::{
    dock::{TabData, Workspace},
    ui::Appearance,
};
use crate::data::files::DirEntry;
use crate::locations::Location;
use egui_kittest::{Harness, kittest::Queryable as _};

fn fixture(appearance: Appearance, grid: bool, inspector: bool) -> App {
    let root = Path::new("/virtual/Projects/DirFleet");
    let mut tab = TabData::from_path(root);
    let mut entries: Vec<DirEntry> = [
        "Documents",
        "Design notes.txt",
        "A very long file name that should truncate gracefully inside a narrow split pane.md",
        "Preview unavailable.bin",
    ]
    .iter()
    .map(|name| DirEntry::test_new(&format!("{}/{name}", root.display())))
    .collect();
    entries[0].meta.entry_type = crate::data::files::EntryType::Directory;
    tab.set_entries(&entries);
    // The core reads the made-up folder as the fixture lists it.
    crate::app::core_link::show_virtual_folder(root, std::sync::Arc::clone(&tab.rows.listing));
    tab.load = crate::app::dock::LoadState::Idle;
    tab.current_path = CurrentPath::One(root.to_path_buf());
    tab.top_display_path.build(root);
    tab.display_type = if grid {
        DisplayType::Icons
    } else {
        DisplayType::List
    };
    let mut tabs = Workspace::from_tabs(vec![tab]);
    tabs.focused = true;
    let mut settings = ApplicationSettings::default();
    // A program every Windows machine has, so the settings page reads the
    // same everywhere.
    settings.core.terminal = r"C:\Windows\System32\cmd.exe".into();
    // Dropped items ask first here, as they did by default in earlier builds.
    settings.core.confirm_drop = true;
    settings.set_appearance(appearance);
    settings.inspector_visible = inspector;
    let mut app = App {
        tabs,
        settings,
        user_locations: Locations {
            locations: vec![
                Location::from_path(root, "DirFleet"),
                Location::from_path("/virtual/Documents", "Documents"),
                Location::from_path("/virtual/Downloads", "Downloads"),
            ],
        },
        ..Default::default()
    };
    // The drives the core knows, the same on every machine.
    app.tabs
        .send_to_core(dirfleet_core::app::Event::DrivesChanged {
            drives: dirfleet_core::app::DriveList(vec![
                crate::drives::test_drive(r"C:\", "Local Disk", crate::drives::DriveKind::Fixed),
                crate::drives::test_drive(r"E:\", "Backup", crate::drives::DriveKind::Removable),
            ]),
        });
    app
}
/// Drops what the app was asked to do and hasn't done yet: the fixture's
/// own first folder among it.
fn discard_queued(harness: &mut Harness<'_, App>) {
    while crate::app::commands::pop(&harness.ctx).is_some() {}
    let _ = harness.state_mut().tabs.take_test_opens();
}

fn draw(root: &mut egui::Ui, app: &mut App) {
    let ctx = &root.ctx().clone();
    let initialized = ctx
        .data(|data| data.get_temp::<bool>(egui::Id::unique("fixture_initialized")))
        .unwrap_or(false);
    if !initialized {
        ui::configure_test(
            ctx,
            ctx.data(|data| data.get_temp::<bool>(egui::Id::unique("fluent_fixture")))
                .unwrap_or(false),
        );
        if let Some(tab) = app.tabs.get_current_tab() {
            let rows = ctx
                .data(|data| data.get_temp::<Vec<usize>>(egui::Id::unique("initial_selection")))
                .unwrap_or_else(|| vec![1]);
            // Drawn at once, and selected in the core, which shows the rows.
            let select = dirfleet_core::app::Event::SetSelection {
                tab: tab.id.number(),
                rows: rows
                    .iter()
                    .filter_map(|&row| u32::try_from(row).ok())
                    .collect(),
            };
            tab.selection.set_rows(rows);
            // The folder shows as the fixture says, as the core keeps it.
            let (id, view) = (
                tab.id,
                dirfleet_core::app::FolderView {
                    display: tab.display_type,
                    ..tab.folder_view
                },
            );
            app.tabs.set_folder_view(id, view);
            app.tabs.send_to_core(select);
        }
        ctx.data_mut(|data| data.insert_temp(egui::Id::unique("fixture_initialized"), true));
        return;
    }
    app.assets.begin_frame();
    app.assets.poll_results(ctx);
    app.render_browser(root);
    app.render_modal(ctx);
    app.assets.wait_for_idle(ctx);
    app.assets.end_frame();
}

fn draw_fluent(root: &mut egui::Ui, app: &mut App) {
    root.ctx()
        .data_mut(|data| data.insert_temp(egui::Id::unique("fluent_fixture"), true));
    draw(root, app);
}

fn picker_harness(size: egui::Vec2) -> (Harness<'static, App>, DirEntry) {
    // A folder of its own, which the core lists as the fixture does.
    let root = Path::new("/virtual/Picker");
    let entry = DirEntry::test_new("/virtual/Picker/picker clip.mp4");
    let mut tab = TabData::from_path(root);
    tab.set_entries(std::slice::from_ref(&entry));
    crate::app::core_link::show_virtual_folder(root, std::sync::Arc::clone(&tab.rows.listing));
    tab.load = crate::app::dock::LoadState::Idle;
    tab.current_path = CurrentPath::One(root.to_path_buf());
    tab.display_type = DisplayType::Icons;
    let mut tabs = Workspace::from_tabs(vec![tab]);
    tabs.focused = true;
    let mut app = App {
        tabs,
        ..Default::default()
    };
    crate::app::thumbnail_choice::clear(&entry.get_path());
    app.open_thumbnail_picker(&entry.get_path());
    assert!(app.thumbnail_picker.is_some(), "the core opened it");
    let mut harness = Harness::builder()
        .with_options(egui_mev_test::snapshot_options())
        .with_size(size)
        .build_ui_state(draw, app);
    harness.run_steps(6);
    (harness, entry)
}

fn picker_choice(entry: &DirEntry) -> Option<std::time::Duration> {
    crate::app::thumbnail_choice::get(
        &entry.get_path(),
        entry.meta.source_revision,
        entry.meta.size,
    )
}

/// The frames the core's picker offers.
fn picker_frames(harness: &Harness<'static, App>) -> Option<usize> {
    harness
        .state()
        .tabs
        .core_view()
        .thumbnail_picker
        .as_ref()
        .map(|picker| picker.frames.len())
}

#[test]
fn thumbnail_picker_fills_gaps_and_applies_a_clicked_frame() {
    let _guard = egui_mev_test::snapshot_lock();
    let (mut harness, entry) = picker_harness(egui::vec2(1100.0, 720.0));
    let before = picker_frames(&harness).expect("open");
    harness
        .get_by_label("Add frames between 0:15 and 1:01")
        .click();
    harness.run_steps(4);
    assert_eq!(picker_frames(&harness), Some(before + 4));
    // With nothing selected there is nothing to apply.
    harness.get_by_label("Use frame").click();
    harness.run_steps(4);
    assert!(harness.state().thumbnail_picker.is_some());

    harness.get_by_label("Frame at 0:15").click();
    harness.run_steps(4);
    harness.get_by_label("Use frame").click();
    harness.run_steps(4);
    assert!(harness.state().thumbnail_picker.is_none(), "must close");
    assert_eq!(picker_frames(&harness), None, "the core closed it too");
    assert_eq!(picker_choice(&entry).map(|at| at.as_secs()), Some(15));
    crate::app::thumbnail_choice::clear(&entry.get_path());
}

#[test]
fn thumbnail_picker_moves_and_applies_by_keyboard() {
    let _guard = egui_mev_test::snapshot_lock();
    let (mut harness, entry) = picker_harness(egui::vec2(480.0, 620.0));
    // The default frame is at 3:00, and the frame before it at 2:17.
    harness.key_press(egui::Key::ArrowLeft);
    harness.run_steps(4);
    harness.key_press(egui::Key::Enter);
    harness.run_steps(4);
    assert!(harness.state().thumbnail_picker.is_none(), "must close");
    assert_eq!(picker_choice(&entry).map(|at| at.as_secs()), Some(137));
    crate::app::thumbnail_choice::clear(&entry.get_path());
}

#[cfg(windows)]
#[test]
fn fluent_windows_grids_compact_settings_and_appearance_switching() {
    let _guard = egui_mev_test::snapshot_lock();
    let mut snapshots = egui_kittest::SnapshotResults::new();
    for (suffix, appearance) in [("dark", Appearance::Dark), ("light", Appearance::Light)] {
        for (layout, size, grid) in [
            ("full", egui::vec2(1100.0, 720.0), false),
            ("grid", egui::vec2(1100.0, 720.0), true),
            ("compact", egui::vec2(640.0, 420.0), false),
        ] {
            let mut harness = Harness::builder()
                .with_options(egui_mev_test::snapshot_options())
                .with_size(size)
                .build_ui_state(draw_fluent, fixture(appearance, grid, true));
            harness.run_steps(12);
            snapshots.add(harness.try_snapshot(format!("fluent_{layout}_{suffix}")));
        }
        let mut app = fixture(appearance, false, false);
        app.display_modal = Some(ModalWindow::Settings);
        let mut harness = Harness::builder()
            .with_options(egui_mev_test::snapshot_options())
            .with_size(egui::vec2(1100.0, 720.0))
            .build_ui_state(draw_fluent, app);
        harness.run_steps(12);
        snapshots.add(harness.try_snapshot(format!("fluent_settings_{suffix}")));
        harness.get_by_label("Appearance").click();
        harness.run_steps(4);
        snapshots.add(harness.try_snapshot(format!("fluent_settings_appearance_{suffix}")));
    }
    let mut harness = Harness::builder()
        .with_options(egui_mev_test::snapshot_options())
        .with_size(egui::vec2(1100.0, 720.0))
        .build_ui_state(draw_fluent, fixture(Appearance::Dark, false, true));
    harness.run_steps(12);
    harness
        .state_mut()
        .settings
        .set_appearance(Appearance::Light);
    harness.run_steps(12);
    snapshots.add(harness.try_snapshot("fluent_appearance_changed_to_light"));
    harness
        .state_mut()
        .settings
        .set_appearance(Appearance::Dark);
    harness.run_steps(12);
    snapshots.add(harness.try_snapshot("fluent_appearance_changed_to_dark"));
    snapshots.unwrap();
}

#[test]
fn fluent_keyboard_search_dialogs_and_split_panes_survive_theme_changes() {
    let _guard = egui_mev_test::snapshot_lock();
    let mut harness = Harness::builder()
        .with_options(egui_mev_test::snapshot_options())
        // This test adds a split pane, and egui_dock 0.23 reports its
        // separators as Splitter without a name; egui_kittest 0.38's
        // accessibility check rejects that upstream gap.
        .with_accessibility_check(false)
        .with_size(egui::vec2(1100.0, 720.0))
        .build_ui_state(draw_fluent, fixture(Appearance::Dark, false, true));
    harness.run_steps(12);
    harness.hover_at(egui::pos2(380.0, 180.0));
    harness.run_steps(2);
    harness.key_press(egui::Key::ArrowDown);
    harness.run_steps(2);
    let ctx = harness.ctx.clone();
    let selected = harness
        .state_mut()
        .inspector_view(&ctx)
        .expect("selection")
        .paths;
    assert!(
        selected[0]
            .to_string_lossy()
            .contains("A very long file name")
    );
    for appearance in [Appearance::Light, Appearance::Dark] {
        harness.state_mut().settings.set_appearance(appearance);
        harness.run_steps(12);
        assert_eq!(
            harness
                .state_mut()
                .inspector_view(&ctx)
                .expect("selection")
                .paths,
            selected
        );
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::F);
        harness.run_steps(2);
        assert!(
            harness
                .state_mut()
                .tabs
                .get_current_tab()
                .expect("tab")
                .search
                .is_some()
        );
        harness.key_press(egui::Key::Escape);
        harness.run_steps(2);
    }
    // Add a second dock pane and render with the changed text cache and theme.
    let mut second = TabData::from_path(Path::new("/virtual/Downloads"));
    second.current_path = CurrentPath::One("/virtual/Downloads".into());
    second.set_entries(&[DirEntry::test_new("/virtual/Downloads/Download.txt")]);
    second.load = crate::app::dock::LoadState::Idle;
    let nodes = harness.state_mut().tabs.split_right(second);
    harness
        .state_mut()
        .tabs
        .dock_mut()
        .set_focused_node_and_surface(egui_dock::NodePath::new(
            egui_dock::SurfaceIndex::main(),
            nodes[0],
        ));
    harness.run_steps(12);
    assert!(harness.state_mut().tabs.get_current_tab().is_some());
    let table_right = ctx.content_rect().right() - harness.state().settings.panels.inspector_width;
    let headers: Vec<_> = harness
        .get_all_by_label("Size")
        .filter(|node| node.rect().top() < 150.0)
        .collect();
    assert_eq!(headers.len(), 2);
    assert!(
        headers
            .iter()
            .all(|node| node.rect().right() <= table_right)
    );
    #[cfg(windows)]
    harness.snapshot("fluent_split_panes_dark");
    // The core renames the selected row of the active pane.
    let ctx = harness.ctx.clone();
    harness.state_mut().rename_selection(&ctx);
    harness.run_steps(12);
    let _ = harness.get_by_label("New name");
    #[cfg(windows)]
    harness.snapshot("fluent_split_panes_rename");
}

#[test]
fn full_window_appearances_and_compact_layouts() {
    let _guard = egui_mev_test::snapshot_lock();
    let mut snapshots = egui_kittest::SnapshotResults::new();
    for (name, appearance, size, grid) in [
        (
            "dirfleet_full_dark",
            Appearance::Dark,
            egui::vec2(1100.0, 720.0),
            false,
        ),
        (
            "dirfleet_full_light",
            Appearance::Light,
            egui::vec2(1100.0, 720.0),
            false,
        ),
        (
            "dirfleet_grid_dark",
            Appearance::Dark,
            egui::vec2(1100.0, 720.0),
            true,
        ),
        (
            "dirfleet_grid_light",
            Appearance::Light,
            egui::vec2(1100.0, 720.0),
            true,
        ),
        (
            "dirfleet_compact_dark",
            Appearance::Dark,
            egui::vec2(640.0, 420.0),
            false,
        ),
        (
            "dirfleet_compact_light",
            Appearance::Light,
            egui::vec2(640.0, 420.0),
            false,
        ),
    ] {
        let mut harness = Harness::builder()
            .with_options(egui_mev_test::snapshot_options())
            .with_size(size)
            .build_ui_state(draw, fixture(appearance, grid, true));
        harness.run_steps(12);
        snapshots.add(harness.try_snapshot(name));
    }
    snapshots.unwrap();
}
#[test]
fn search_settings_and_overlay_snapshots() {
    let _guard = egui_mev_test::snapshot_lock();
    let mut snapshots = egui_kittest::SnapshotResults::new();
    let mut app = fixture(Appearance::Dark, false, false);
    let id = app.tabs.get_current_index().expect("tab");
    app.tabs.edit_search(
        id,
        Some(&Search {
            value: "notes".into(),
            depth: 3,
            case_sensitive: true,
            chips: crate::app::search::query::parse("ext:pdf -draft").chips,
            ..Default::default()
        }),
        true,
    );
    let mut harness = Harness::builder()
        .with_options(egui_mev_test::snapshot_options())
        .with_size(egui::vec2(1100.0, 720.0))
        .build_ui_state(draw, app);
    harness.run_steps(12);
    snapshots.add(harness.try_snapshot("dirfleet_search_bar"));
    harness.get_by_label("+ Filter").click();
    harness.run_steps(4);
    snapshots.add(harness.try_snapshot("dirfleet_search_options"));
    harness.key_press(egui::Key::Escape);
    harness.run_steps(2);
    harness.get_by_label("Extension: .pdf").click();
    harness.run_steps(6);
    snapshots.add(harness.try_snapshot("dirfleet_search_pill_editor"));
    let mut app = fixture(Appearance::Light, false, false);
    app.display_modal = Some(ModalWindow::Settings);
    let mut harness = Harness::builder()
        .with_options(egui_mev_test::snapshot_options())
        .with_size(egui::vec2(1100.0, 720.0))
        .build_ui_state(draw, app);
    harness.run_steps(12);
    snapshots.add(harness.try_snapshot("dirfleet_settings_light"));
    // The dialog keeps its size and place on every page.
    let frame = harness.get_by_label("Close (Esc)").rect();
    for (page, name) in [
        ("Appearance", "appearance"),
        ("Files & folders", "files"),
        ("Previews", "previews"),
        ("Keyboard", "keyboard"),
    ] {
        harness.get_by_label(page).click();
        harness.run_steps(4);
        snapshots.add(harness.try_snapshot(format!("dirfleet_settings_{name}")));
        assert_eq!(harness.get_by_label("Close (Esc)").rect(), frame, "{page}");
    }
    // Narrow windows show the pages as tabs.
    let mut app = fixture(Appearance::Dark, false, false);
    app.display_modal = Some(ModalWindow::Settings);
    let mut harness = Harness::builder()
        .with_options(egui_mev_test::snapshot_options())
        .with_size(egui::vec2(640.0, 420.0))
        .build_ui_state(draw, app);
    harness.run_steps(12);
    snapshots.add(harness.try_snapshot("dirfleet_settings_compact"));
    let mut app = fixture(Appearance::Dark, false, false);
    app.tabs.window_mut().inspector_overlay = true;
    let mut harness = Harness::builder()
        .with_options(egui_mev_test::snapshot_options())
        .with_size(egui::vec2(640.0, 420.0))
        .build_ui_state(draw, app);
    harness.run_steps(12);
    snapshots.add(harness.try_snapshot("dirfleet_inspector_overlay"));
    snapshots.unwrap();
}
#[test]
fn auto_collapse_keeps_preferences_and_toggle_opens_overlay() {
    let _guard = egui_mev_test::snapshot_lock();
    let ctx = egui::Context::default();
    let mut app = fixture(Appearance::Dark, false, true);
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(640.0, 420.0),
            )),
            ..Default::default()
        },
        |root| {
            let ctx = root.ctx();
            app.handle_action(ctx, ActionToPerform::ToggleSidebar);
            app.handle_action(ctx, ActionToPerform::ToggleInspector);
        },
    );
    output.textures_delta.clear();
    assert!(app.settings.panels.sidebar_shown && app.settings.inspector_visible);
    assert!(app.tabs.window().sidebar_overlay && app.tabs.window().inspector_overlay);
}

#[test]
fn inspector_selection_states_and_split_panes() {
    let _guard = egui_mev_test::snapshot_lock();
    let mut snapshots = egui_kittest::SnapshotResults::new();
    for (name, indices) in [
        ("dirfleet_inspector_empty", Vec::<usize>::new()),
        ("dirfleet_inspector_multiple", vec![1usize, 2]),
        ("dirfleet_inspector_folder", vec![0usize]),
    ] {
        let mut harness = Harness::builder()
            .with_options(egui_mev_test::snapshot_options())
            .with_size(egui::vec2(1100.0, 720.0))
            .build_ui_state(
                move |root, app| {
                    root.ctx().data_mut(|data| {
                        data.insert_temp(egui::Id::unique("initial_selection"), indices.clone())
                    });
                    draw(root, app);
                },
                fixture(Appearance::Dark, false, true),
            );
        harness.run_steps(12);
        snapshots.add(harness.try_snapshot(name));
    }
    let mut app = fixture(Appearance::Dark, false, false);
    let mut second = TabData::from_path(Path::new("/virtual/Downloads"));
    second.current_path = CurrentPath::One("/virtual/Downloads".into());
    second.set_entries(&[DirEntry::test_new(
        "/virtual/Downloads/A long downloaded file name.txt",
    )]);
    second.load = crate::app::dock::LoadState::Idle;
    let nodes = app.tabs.split_right(second);
    app.tabs
        .dock_mut()
        .set_focused_node_and_surface(egui_dock::NodePath::new(
            egui_dock::SurfaceIndex::main(),
            nodes[0],
        ));
    let mut harness = Harness::builder()
        .with_options(egui_mev_test::snapshot_options())
        // egui_dock 0.23 reports its separators as Splitter without a name;
        // egui_kittest 0.38's accessibility check rejects that upstream gap.
        .with_accessibility_check(false)
        .with_size(egui::vec2(1100.0, 720.0))
        .build_ui_state(draw, app);
    harness.run_steps(12);
    snapshots.add(harness.try_snapshot("dirfleet_split_panes"));
    snapshots.unwrap();
}

#[test]
fn inspector_preview_loading_ready_and_failure() {
    let _guard = egui_mev_test::snapshot_lock();
    let mut snapshots = egui_kittest::SnapshotResults::new();
    for (name, state) in [
        ("dirfleet_preview_loading", 0),
        ("dirfleet_preview_failure", 1),
        ("dirfleet_preview_ready", 2),
    ] {
        let mut assets = assets::AssetManager::default();
        let retried = std::rc::Rc::new(std::cell::Cell::new(false));
        let asked = retried.clone();
        let mut harness = Harness::builder()
            .with_options(egui_mev_test::snapshot_options())
            .with_size(egui::vec2(320.0, 300.0))
            .build_ui(|root| {
                ui::configure_test(root.ctx(), false);
                root.ctx().set_theme(egui::Theme::Dark);
                egui::CentralPanel::default().show(root, |ui| {
                    let preview = match state {
                        0 => assets::Preview::Pending,
                        1 => assets::Preview::Unavailable {
                            reason: "Decoder unavailable".into(),
                        },
                        _ => assets::Preview::Ready(ui.ctx().load_texture(
                            "preview_fixture",
                            egui::ColorImage::filled(
                                [160, 90],
                                egui::Color32::from_rgb(30, 100, 180),
                            ),
                            egui::TextureOptions::LINEAR,
                        )),
                    };
                    ui::card(ui).show(ui, |ui| {
                        let retry = inspector::render_preview(
                            ui,
                            &mut assets,
                            &DirEntry::test_new("/virtual/movie.mp4"),
                            preview,
                            egui::vec2(240.0, 240.0),
                        );
                        if retry {
                            retried.set(true);
                        }
                    });
                });
            });
        harness.run_steps(12);
        snapshots.add(harness.try_snapshot(name));
        if state == 1 {
            harness.get_by_label("Try Again").click();
            harness.run_steps(2);
            assert!(asked.get(), "Try Again asks the core again");
        }
    }
    snapshots.unwrap();
}

#[test]
fn appearance_change_keeps_file_labels_visible() {
    let _guard = egui_mev_test::snapshot_lock();
    let mut harness = Harness::builder()
        .with_options(egui_mev_test::snapshot_options())
        .with_size(egui::vec2(1100.0, 720.0))
        .build_ui_state(draw, fixture(Appearance::Dark, false, true));
    harness.run_steps(12);
    harness
        .state_mut()
        .settings
        .set_appearance(Appearance::Light);
    harness.run_steps(12);
    harness.snapshot("dirfleet_appearance_changed_to_light");
}

#[test]
fn keyboard_selection_and_search_follow_the_active_pane() {
    let _guard = egui_mev_test::snapshot_lock();
    let mut harness = Harness::builder()
        .with_options(egui_mev_test::snapshot_options())
        .with_size(egui::vec2(1100.0, 720.0))
        .build_ui_state(draw, fixture(Appearance::Dark, false, true));
    harness.run_steps(12);
    harness.hover_at(egui::pos2(380.0, 160.0));
    harness.run_steps(2);
    harness.key_press(egui::Key::ArrowDown);
    harness.run_steps(2);
    let ctx = harness.ctx.clone();
    let view = harness.state_mut().inspector_view(&ctx).expect("inspector");
    assert!(
        view.paths[0]
            .to_string_lossy()
            .contains("A very long file name")
    );
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::F);
    harness.run_steps(2);
    assert!(
        harness
            .state_mut()
            .tabs
            .get_current_tab()
            .expect("tab")
            .search
            .is_some()
    );
    // Ctrl+F focuses an open search instead of closing it; Esc closes it.
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::F);
    harness.run_steps(2);
    assert!(
        harness
            .state_mut()
            .tabs
            .get_current_tab()
            .expect("tab")
            .search
            .is_some()
    );
    harness.key_press(egui::Key::Escape);
    harness.run_steps(2);
    assert!(
        harness
            .state_mut()
            .tabs
            .get_current_tab()
            .expect("tab")
            .search
            .is_none()
    );
}

#[test]
fn command_palette_supports_keyboard_choice() {
    let _guard = egui_mev_test::snapshot_lock();
    let mut app = fixture(Appearance::Dark, false, false);
    app.open_palette();
    let mut harness = Harness::builder()
        .with_options(egui_mev_test::snapshot_options())
        .with_size(egui::vec2(1100.0, 720.0))
        .build_ui_state(draw, app);
    harness.run_steps(12);
    discard_queued(&mut harness);
    let snapshot = harness.try_snapshot("dirfleet_commands");
    // What the palette offers is the core's, for the text typed.
    harness
        .state_mut()
        .tabs
        .send_to_core(dirfleet_core::app::Event::SetPaletteText {
            text: "inspector".into(),
        });
    harness.run_steps(2);
    let items = harness
        .state()
        .tabs
        .core_view()
        .palette
        .clone()
        .expect("open")
        .items;
    let row = items
        .iter()
        .position(|item| {
            item.target
                == dirfleet_core::app::PaletteTarget::Command(
                    dirfleet_core::app::CommandId::ToggleInspector,
                )
        })
        .expect("offered");
    for _ in 0..row {
        harness.key_press(egui::Key::ArrowDown);
        harness.run_steps(1);
    }
    harness.key_press(egui::Key::Enter);
    harness.run_steps(2);
    assert_eq!(harness.state().display_modal, None, "the palette closed");
    assert!(harness.state().tabs.core_view().palette.is_none());
    let action = crate::app::commands::pop(&harness.ctx);
    assert!(
        matches!(action, Some(ActionToPerform::ToggleInspector)),
        "received {action:?}"
    );
    snapshot.expect("command palette snapshot");
}

/// A second window draws, gets the commands scheduled from it, and closes
/// with its tabs. (Tests draw one window per frame: embedded viewports
/// would share the main window's panel ids.)
#[test]
fn second_window_draws_takes_its_commands_and_closes() {
    let _guard = egui_mev_test::snapshot_lock();
    let shown = egui::Id::unique("shown_window");
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1100.0, 720.0))
        .build_ui_state(
            |root, app: &mut App| {
                let window = root
                    .ctx()
                    .data(|data| data.get_temp::<dock::WindowId>(shown))
                    .unwrap_or(dock::WindowId::MAIN);
                app.tabs.set_current_window(window);
                let ctx = root.ctx().clone();
                commands::in_window(&ctx, window, || draw(root, app));
            },
            fixture(Appearance::Dark, false, false),
        );
    harness.run_steps(2);
    let ctx = harness.ctx.clone();
    let folder = std::env::temp_dir();
    harness
        .state_mut()
        .handle_action(&ctx, ActionToPerform::NewWindow(folder.clone()));
    let second = harness.state().tabs.window_ids()[1];
    harness.state_mut().drain_command_queue(&ctx);
    ctx.data_mut(|data| data.insert_temp(shown, second));
    harness.run_steps(4);
    ctx.data_mut(|data| data.insert_temp(shown, dock::WindowId::MAIN));
    harness.run_steps(1);
    let app = harness.state_mut();
    assert_eq!(app.tabs.window_ids(), vec![dock::WindowId::MAIN, second]);
    app.tabs.set_current_window(second);
    assert_eq!(app.tabs.get_current_path(), Some(folder));

    // "New tab" scheduled from the second window opens there.
    commands::in_window(&ctx, second, || {
        ActionToPerform::RunCommand(keymap::Command::NewTab).schedule(&ctx);
    });
    app.tabs.set_current_window(dock::WindowId::MAIN);
    app.drain_command_queue(&ctx);
    app.tabs.set_current_window(second);
    assert_eq!(app.tabs.window().tab_ids().count(), 2);
    app.tabs.set_current_window(dock::WindowId::MAIN);
    assert_eq!(app.tabs.window().tab_ids().count(), 1);

    harness.state_mut().tabs.close_window(second);
    harness.run_steps(2);
    let app = harness.state_mut();
    assert_eq!(app.tabs.window_ids(), vec![dock::WindowId::MAIN]);
    assert_eq!(app.tabs.take_retired().len(), 2);
}

#[test]
fn path_editor_takes_focus_and_compact_overlay_dismisses() {
    let _guard = egui_mev_test::snapshot_lock();
    let mut harness = Harness::builder()
        .with_options(egui_mev_test::snapshot_options())
        .with_size(egui::vec2(640.0, 420.0))
        .build_ui_state(draw, fixture(Appearance::Dark, false, true));
    harness.run_steps(12);
    let ctx = harness.ctx.clone();
    let id = harness.state_mut().tabs.get_current_tab().expect("tab").id;
    harness
        .state_mut()
        .handle_action(&ctx, ActionToPerform::ToggleTopEdit);
    harness.run_steps(2);
    assert_eq!(
        ctx.memory(egui::Memory::focused),
        Some(egui::Id::unique(("path_editor", id)))
    );
    discard_queued(&mut harness);
    harness.key_press(egui::Key::Escape);
    harness.run_steps(2);
    let action = crate::app::commands::pop(&ctx).expect("close path editor");
    assert!(matches!(action, ActionToPerform::ToggleTopEdit));
    harness.state_mut().handle_action(&ctx, action);
    let tab = harness.state_mut().tabs.get_tab_by_id(id).expect("tab");
    assert!(tab.path_edit.is_none());
    harness
        .state_mut()
        .handle_action(&ctx, ActionToPerform::ToggleSidebar);
    harness.run_steps(12);
    assert!(harness.state().tabs.window().sidebar_overlay);
    harness.key_press(egui::Key::Escape);
    harness.run_steps(2);
    assert!(!harness.state().tabs.window().sidebar_overlay);
    assert!(harness.state().settings.panels.sidebar_shown);
}

/// A window with the path editor open and focused on `info`.
fn path_editor_harness(
    appearance: Appearance,
    info: crate::app::directory_path_info::DirectoryPathInfo,
) -> Harness<'static, App> {
    let mut app = fixture(appearance, false, false);
    let tab = app.tabs.get_current_tab().expect("tab");
    tab.path_edit = Some(info);
    let id = tab.id;
    let mut harness = Harness::builder()
        .with_options(egui_mev_test::snapshot_options())
        .with_size(egui::vec2(900.0, 560.0))
        .build_ui_state(draw, app);
    harness.run_steps(4);
    harness
        .ctx
        .memory_mut(|memory| memory.request_focus(egui::Id::unique(("path_editor", id))));
    harness.run_steps(4);
    harness
}

/// What the editor asked for: where the tab should go, which new tab to open
/// and whether it closes.
fn take_path_actions(ctx: &egui::Context) -> (Vec<PathBuf>, Vec<PathBuf>, bool) {
    let (mut moved, mut opened, mut closed) = (Vec::new(), Vec::new(), false);
    while let Some(action) = crate::app::commands::pop(ctx) {
        match action {
            ActionToPerform::TabAction(_, commands::TabAction::ChangePaths(path)) => {
                moved.push(path.single_path().expect("one path"));
            }
            ActionToPerform::NewTab(path) => opened.push(path),
            ActionToPerform::ToggleTopEdit => closed = true,
            _ => {}
        }
    }
    (moved, opened, closed)
}

/// A real folder with `Alpha/Inner` and `Beta` in it.
fn path_editor_folder(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("lwa_fm_path_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("Alpha").join("Inner")).expect("create folders");
    std::fs::create_dir_all(root.join("Beta")).expect("create folders");
    root
}

#[test]
fn path_editor_enter_opens_the_typed_path_not_the_hovered_row() {
    use crate::app::directory_path_info::DirectoryPathInfo;
    let _guard = egui_mev_test::snapshot_lock();
    let root = path_editor_folder("hover");
    let mut harness = path_editor_harness(Appearance::Dark, DirectoryPathInfo::build(&root));
    discard_queued(&mut harness);
    harness.get_by_label("Beta").hover();
    harness.run_steps(2);
    harness.key_press(egui::Key::Enter);
    harness.run_steps(1);
    let (moved, _, closed) = take_path_actions(&harness.ctx);
    assert_eq!(moved, std::slice::from_ref(&root));
    assert!(closed);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn path_editor_arrow_keys_choose_the_row_enter_opens() {
    use crate::app::directory_path_info::DirectoryPathInfo;
    let _guard = egui_mev_test::snapshot_lock();
    let root = path_editor_folder("arrows");
    let mut harness = path_editor_harness(Appearance::Dark, DirectoryPathInfo::build(&root));
    discard_queued(&mut harness);
    harness.key_press(egui::Key::ArrowDown);
    harness.key_press(egui::Key::ArrowDown);
    harness.run_steps(1);
    harness.key_press(egui::Key::Enter);
    harness.run_steps(1);
    let (moved, _, closed) = take_path_actions(&harness.ctx);
    assert_eq!(moved, [root.join("Beta")]);
    assert!(closed);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn path_editor_tab_completes_keeps_focus_and_lists_the_next_level() {
    use crate::app::directory_path_info::DirectoryPathInfo;
    let _guard = egui_mev_test::snapshot_lock();
    let root = path_editor_folder("tab");
    let mut harness = path_editor_harness(Appearance::Dark, DirectoryPathInfo::build(&root));
    let ctx = harness.ctx.clone();
    let focused = ctx.memory(egui::Memory::focused);
    assert!(focused.is_some());
    harness.key_press(egui::Key::Tab);
    harness.run_steps(3);
    assert_eq!(ctx.memory(egui::Memory::focused), focused);
    let tab = harness.state_mut().tabs.get_current_tab().expect("tab");
    let info = tab.path_edit.as_ref().expect("still editing");
    let expected = format!(
        "{}{}",
        root.join("Alpha").display(),
        std::path::MAIN_SEPARATOR
    );
    assert_eq!(info.text_input, expected);
    assert!(harness.query_by_label("Inner").is_some());
    assert!(harness.query_by_label("Beta").is_none());
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn path_editor_click_navigates_and_command_click_opens_a_tab() {
    use crate::app::directory_path_info::DirectoryPathInfo;
    let _guard = egui_mev_test::snapshot_lock();
    let root = path_editor_folder("click");
    let mut harness = path_editor_harness(Appearance::Dark, DirectoryPathInfo::build(&root));
    discard_queued(&mut harness);
    harness.get_by_label("Beta").click();
    harness.run_steps(2);
    let (moved, opened, closed) = take_path_actions(&harness.ctx);
    assert_eq!(moved, [root.join("Beta")]);
    assert_eq!(opened, Vec::<PathBuf>::new());
    assert!(closed);

    let mut harness = path_editor_harness(Appearance::Dark, DirectoryPathInfo::build(&root));
    discard_queued(&mut harness);
    harness
        .get_by_label("Beta")
        .click_modifiers(egui::Modifiers::COMMAND);
    harness.run_steps(2);
    let (moved, opened, closed) = take_path_actions(&harness.ctx);
    assert_eq!(moved, Vec::<PathBuf>::new());
    assert_eq!(opened, [root.join("Beta")]);
    assert!(closed);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn path_editor_closes_when_pressed_outside_and_stays_when_pressed_inside() {
    use crate::app::directory_path_info::DirectoryPathInfo;
    let _guard = egui_mev_test::snapshot_lock();
    let root = Path::new("/virtual/Projects/DirFleet");
    let mut harness = path_editor_harness(
        Appearance::Dark,
        DirectoryPathInfo::with_children(root, &["Alpha", "Beta"]),
    );
    let press = |harness: &mut Harness<'static, App>, pos: egui::Pos2| {
        harness
            .input_mut()
            .events
            .push(egui::Event::PointerMoved(pos));
        harness.input_mut().events.push(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        });
        harness.run_steps(2);
        harness.input_mut().events.push(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        });
        harness.run_steps(2);
    };
    let id = harness.state_mut().tabs.get_current_tab().expect("tab").id;
    let field = harness
        .ctx
        .read_response(egui::Id::unique(("path_editor", id)))
        .expect("path field")
        .rect
        .center();
    press(&mut harness, field);
    let tab = harness.state_mut().tabs.get_current_tab().expect("tab");
    assert!(tab.path_edit.is_some());
    press(&mut harness, egui::pos2(800.0, 500.0));
    let tab = harness.state_mut().tabs.get_current_tab().expect("tab");
    assert!(tab.path_edit.is_none());
}

#[test]
fn path_editor_scrolls_the_chosen_row_into_view() {
    use crate::app::directory_path_info::DirectoryPathInfo;
    let _guard = egui_mev_test::snapshot_lock();
    let names: Vec<String> = (0..40).map(|i| format!("Folder {i:02}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let root = Path::new("/virtual/Projects/DirFleet");
    let mut harness = path_editor_harness(
        Appearance::Dark,
        DirectoryPathInfo::with_children(root, &names),
    );
    // Only the rows in view are drawn.
    assert!(harness.query_by_label("Folder 00").is_some());
    assert!(harness.query_by_label("Folder 30").is_none());
    for _ in 0..=30 {
        harness.key_press(egui::Key::ArrowDown);
    }
    harness.run_steps(2);
    assert!(harness.query_by_label("Folder 30").is_some());
    assert!(harness.query_by_label("Folder 00").is_none());
}

#[test]
fn path_editor_dropdown_snapshots() {
    use crate::app::directory_path_info::DirectoryPathInfo;
    let _guard = egui_mev_test::snapshot_lock();
    let mut snapshots = egui_kittest::SnapshotResults::new();
    let root = Path::new("/virtual/Projects/DirFleet");
    let names = [
        "24_Ambience_Sounds",
        "A folder with a name long enough that it has to be cut off before it reaches the edge of the dropdown list",
        "AltLogos",
        "Asset_Files",
        "Base Software",
        "bevy-main",
        "bevy-release-0.18.1",
        "binaryen-version_129",
        "blender-mcp-main",
        "bushes",
        "CaRpg_0.19",
    ];
    let typed = |text: &str| {
        let mut info = DirectoryPathInfo::with_children(root, &names);
        info.text_input = format!("{}/{text}", root.display());
        info.mark_edited();
        info
    };
    let mut harness = path_editor_harness(
        Appearance::Dark,
        DirectoryPathInfo::with_children(root, &names),
    );
    harness.key_press(egui::Key::ArrowDown);
    harness.run_steps(2);
    snapshots.add(harness.try_snapshot("dirfleet_path_editor_dark"));
    let mut harness = path_editor_harness(
        Appearance::Light,
        DirectoryPathInfo::with_children(root, &names),
    );
    harness.key_press(egui::Key::ArrowDown);
    harness.run_steps(2);
    snapshots.add(harness.try_snapshot("dirfleet_path_editor_light"));
    let mut harness = path_editor_harness(Appearance::Dark, typed("bev"));
    snapshots.add(harness.try_snapshot("dirfleet_path_editor_filtered"));
    let mut harness = path_editor_harness(Appearance::Dark, typed("zzz"));
    snapshots.add(harness.try_snapshot("dirfleet_path_editor_empty"));
    let mut shortcuts = typed("").with_shortcuts(
        vec![(
            "Invoices".to_owned(),
            PathBuf::from("/virtual/Work/Invoices"),
        )],
        &[PathBuf::from("/virtual/Archive/2026/Invoices old")],
    );
    "inv".clone_into(&mut shortcuts.text_input);
    let mut harness = path_editor_harness(Appearance::Dark, shortcuts);
    snapshots.add(harness.try_snapshot("dirfleet_path_editor_shortcuts"));
}

#[test]
fn keyboard_selects_and_renames_without_hovering_the_list() {
    let _guard = egui_mev_test::snapshot_lock();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1100.0, 720.0))
        .build_ui_state(draw, fixture(Appearance::Dark, false, true));
    harness.run_steps(12);
    let visible = harness
        .state_mut()
        .tabs
        .get_current_tab()
        .expect("tab")
        .rows
        .order
        .len();
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    harness.run_steps(2);
    let selected = |harness: &mut Harness<'_, App>| {
        harness
            .state_mut()
            .tabs
            .get_current_tab()
            .expect("tab")
            .selection
            .len()
    };
    assert_eq!(selected(&mut harness), visible);
    harness.key_press(egui::Key::Escape);
    harness.run_steps(2);
    assert_eq!(selected(&mut harness), 0);
    harness.key_press(egui::Key::End);
    harness.run_steps(2);
    assert_eq!(selected(&mut harness), 1);
    harness.key_press_modifiers(egui::Modifiers::SHIFT, egui::Key::Home);
    harness.run_steps(2);
    assert_eq!(selected(&mut harness), visible);
    // F2 with several items selected renames them together.
    harness.key_press(egui::Key::F2);
    harness.run_steps(2);
    assert_eq!(
        harness.state().display_modal,
        Some(ModalWindow::BatchRename)
    );
    let _ = harness.get_by_label("Find and replace");
    harness.key_press(egui::Key::Escape);
    harness.run_steps(2);
    // The test frame doesn't process queued actions; run them like the app.
    let ctx = harness.ctx.clone();
    harness.state_mut().drain_command_queue(&ctx);
    assert_eq!(harness.state().display_modal, None);
    // With one item, F2 renames just that one.
    harness.key_press(egui::Key::Home);
    harness.run_steps(2);
    assert_eq!(selected(&mut harness), 1);
    harness.key_press(egui::Key::F2);
    harness.run_steps(2);
    assert_eq!(harness.state().display_modal, Some(ModalWindow::Rename));
    let _ = harness.get_by_label("New name");
}

#[test]
fn settings_switches_restore_defaults_and_close() {
    let _guard = egui_mev_test::snapshot_lock();
    let mut app = fixture(Appearance::Dark, false, false);
    app.display_modal = Some(ModalWindow::Settings);
    let mut harness = Harness::builder()
        .with_options(egui_mev_test::snapshot_options())
        .with_size(egui::vec2(1100.0, 720.0))
        .build_ui_state(draw, app);
    harness.run_steps(4);
    harness.get_by_label("Appearance").click();
    harness.run_steps(3);
    harness.get_by_label("File inspector").click();
    harness.run_steps(3);
    assert!(harness.state().settings.inspector_visible);

    // Restoring takes a second, confirming click. The button sits below the
    // page's rows, so scroll it into view first.
    harness.get_by_label("File inspector").hover();
    harness.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -400.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
        modifiers: egui::Modifiers::NONE,
    });
    harness.run_steps(4);
    harness.get_by_label("Restore defaults").click();
    harness.run_steps(2);
    assert!(harness.state().settings.inspector_visible, "not yet");
    harness.get_by_label("Click again to restore").click();
    harness.run_steps(2);
    assert!(!harness.state().settings.inspector_visible);

    harness.key_press(egui::Key::Escape);
    harness.run_steps(2);
    let ctx = harness.ctx.clone();
    harness.state_mut().drain_command_queue(&ctx);
    assert_eq!(harness.state().display_modal, None);
}

/// The Full Disk Access banner shows while the core offers it, and its
/// buttons go to the core: "Not now" hides it.
#[cfg(target_os = "macos")]
#[test]
fn the_disk_access_banner_is_the_core_s() {
    let _guard = egui_mev_test::snapshot_lock();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1100.0, 720.0))
        .build_ui_state(draw, fixture(Appearance::Dark, false, false));
    harness.run_steps(4);
    assert!(harness.query_by_label("Not now").is_none());
    // As a built app without the grant finds.
    harness
        .state_mut()
        .tabs
        .send_to_core(dirfleet_core::app::Event::DiskAccessChecked {
            found: dirfleet_core::app::DiskAccess {
                applies: true,
                granted: false,
            },
        });
    harness.run_steps(2);
    harness.get_by_label("Not now").click();
    harness.run_steps(2);
    assert_eq!(
        harness.state().tabs.core_view().access.prompt,
        dirfleet_core::app::DiskAccessPrompt::Hidden
    );
    assert!(harness.query_by_label("Not now").is_none());
}

/// "Reset all" on the Previews page has the core forget every chosen frame.
#[test]
fn chosen_thumbnails_are_reset_through_the_core() {
    let _guard = egui_mev_test::snapshot_lock();
    let clip = Path::new("/virtual/reset all/clip.mp4");
    crate::app::thumbnail_choice::set(clip, 1, 2, std::time::Duration::from_secs(1));
    let mut app = fixture(Appearance::Dark, false, false);
    app.display_modal = Some(ModalWindow::Settings);
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1100.0, 720.0))
        .build_ui_state(draw, app);
    harness.run_steps(4);
    harness.get_by_label("Previews").click();
    harness.run_steps(3);
    harness.get_by_label("Reset all").click();
    harness.run_steps(1);
    send_queued_core_events(&mut harness);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while crate::app::thumbnail_choice::has(clip) {
        assert!(std::time::Instant::now() < deadline, "never reset");
        std::thread::sleep(std::time::Duration::from_millis(5));
        let ctx = harness.ctx.clone();
        harness.state_mut().tabs.begin_frame(&ctx);
    }
}

/// The fixture with 200 files, enough to scroll in either view.
fn long_fixture(grid: bool) -> App {
    let mut app = fixture(Appearance::Dark, grid, false);
    let root = Path::new("/virtual/Projects/DirFleet");
    let entries: Vec<DirEntry> = (0..200)
        .map(|i| DirEntry::test_new(&format!("{}/file {i:03}.txt", root.display())))
        .collect();
    show_entries(&mut app, &entries);
    app
}

/// The fixture's tab shows `entries`, and the core reads them again.
fn show_entries(app: &mut App, entries: &[DirEntry]) {
    let tab = app.tabs.get_current_tab().expect("tab");
    tab.set_entries(entries);
    let (id, path) = (tab.id, tab.current_path.single_path().expect("a folder"));
    crate::app::core_link::show_virtual_folder(&path, std::sync::Arc::clone(&tab.rows.listing));
    app.tabs
        .send_to_core(dirfleet_core::app::Event::Refresh { tab: id.number() });
}

/// The cursor row, and whether all of it was on screen when last drawn.
fn cursor_shown(harness: &mut Harness<'_, App>) -> (usize, bool) {
    let tab = harness.state_mut().tabs.get_current_tab().expect("tab");
    let cursor = tab.selection.cursor().expect("cursor");
    (cursor, tab.view.shows(cursor))
}

#[test]
fn keyboard_moves_keep_the_cursor_in_view() {
    let _guard = egui_mev_test::snapshot_lock();
    for grid in [false, true] {
        let mut harness = Harness::builder()
            .with_size(egui::vec2(1100.0, 720.0))
            .build_ui_state(draw, long_fixture(grid));
        harness.run_steps(6);
        let press = |harness: &mut Harness<'_, App>, key| {
            harness.key_press(key);
            harness.run_steps(3);
        };
        press(&mut harness, egui::Key::End);
        assert_eq!(cursor_shown(&mut harness), (199, true), "End, grid {grid}");
        press(&mut harness, egui::Key::Home);
        assert_eq!(cursor_shown(&mut harness), (0, true), "Home, grid {grid}");
        press(&mut harness, egui::Key::PageDown);
        press(&mut harness, egui::Key::PageDown);
        let (row, shown) = cursor_shown(&mut harness);
        assert!(row > 0 && shown, "Page Down to {row}, grid {grid}");

        // Stepping past the bottom edge scrolls by about one row, not by
        // half a screen.
        press(&mut harness, egui::Key::Home);
        let page = harness
            .state_mut()
            .tabs
            .get_current_tab()
            .expect("tab")
            .view
            .page_rows;
        let columns = harness
            .state_mut()
            .tabs
            .get_current_tab()
            .expect("tab")
            .view
            .columns;
        for _ in 0..=page {
            press(&mut harness, egui::Key::ArrowDown);
        }
        let before = harness
            .state_mut()
            .tabs
            .get_current_tab()
            .expect("tab")
            .view
            .scroll_y;
        press(&mut harness, egui::Key::ArrowDown);
        let view = &harness
            .state_mut()
            .tabs
            .get_current_tab()
            .expect("tab")
            .view;
        let moved = view.scroll_y - before;
        assert!(
            moved <= view.row_pitch * 1.5,
            "scrolled {moved} for one row of {}, grid {grid}",
            view.row_pitch
        );
        let (row, shown) = cursor_shown(&mut harness);
        assert_eq!(row, (page + 2) * columns, "grid {grid}");
        assert!(shown, "ArrowDown past the edge, grid {grid}");
    }

    // Type-to-select jumps to and reveals a name far down the list.
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1100.0, 720.0))
        .build_ui_state(draw, long_fixture(false));
    harness.run_steps(6);
    harness.event(egui::Event::Text("file 150".into()));
    // The core jumps; the view scrolls on the frame after.
    harness.run_steps(4);
    assert_eq!(cursor_shown(&mut harness), (150, true));
}

#[test]
fn navigation_keeps_your_place() {
    let _guard = egui_mev_test::snapshot_lock();
    let root = PathBuf::from("/virtual/Projects/DirFleet");
    let parent = Path::new("/virtual/Projects");
    let mut above = DirEntry::test_new(&root.to_string_lossy());
    above.meta.entry_type = crate::data::files::EntryType::Directory;
    let siblings = [
        DirEntry::test_new("/virtual/Projects/Atlas.txt"),
        above,
        DirEntry::test_new("/virtual/Projects/Zebra.txt"),
    ];
    crate::app::core_link::show_virtual_folder(
        parent,
        std::sync::Arc::new(crate::data::files::Listing::from_entries(&siblings)),
    );
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1100.0, 720.0))
        .build_ui_state(draw, long_fixture(false));
    harness.run_steps(6);
    let id = harness.state_mut().tabs.get_current_index().expect("tab");
    harness.state_mut().tabs.select_rows(id, [42]);
    // The first row on screen, as the view says when it scrolls.
    harness
        .state_mut()
        .tabs
        .send_to_core(dirfleet_core::app::Event::ViewportChanged {
            tab: id.number(),
            first_row: 30,
            rows: 20,
        });
    let selected = |harness: &mut Harness<'_, App>| {
        let tab = harness.state_mut().tabs.get_current_tab().expect("tab");
        tab.selection
            .rows()
            .filter_map(|row| tab.entry_at(row).map(|entry| entry.file_name.to_owned()))
            .collect::<Vec<_>>()
    };

    // Going up selects the folder you came from.
    let ctx = harness.ctx.clone();
    harness
        .state_mut()
        .run_command(&ctx, crate::app::keymap::Command::Up);
    harness.run_steps(6);
    assert_eq!(
        harness.state_mut().tabs.get_current_path().as_deref(),
        Some(parent)
    );
    assert_eq!(selected(&mut harness), ["DirFleet"]);

    // Back returns to the selection you left, with the row you saw first
    // at the top.
    harness
        .state_mut()
        .run_command(&ctx, crate::app::keymap::Command::Back);
    harness.run_steps(6);
    assert_eq!(harness.state_mut().tabs.get_current_path(), Some(root));
    assert_eq!(selected(&mut harness), ["file 042.txt"]);
    let tab = harness.state_mut().tabs.get_current_tab().expect("tab");
    assert!(
        30.0f32
            .mul_add(-tab.view.row_pitch, tab.view.scroll_y)
            .abs()
            < 1.0,
        "scrolled to {} with rows {} apart",
        tab.view.scroll_y,
        tab.view.row_pitch
    );
}

#[test]
fn keyboard_cursor_ring_snapshot() {
    let _guard = egui_mev_test::snapshot_lock();
    let mut harness = Harness::builder()
        .with_options(egui_mev_test::snapshot_options())
        .with_size(egui::vec2(1100.0, 720.0))
        .build_ui_state(draw, fixture(Appearance::Dark, false, false));
    harness.run_steps(6);
    // Ctrl+↓ moves the cursor without selecting: the ring shows where.
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::ArrowDown);
    harness.run_steps(4);
    harness.snapshot("dirfleet_list_cursor");
}

/// The pills in the open search, as their labels.
fn pill_labels(harness: &mut Harness<'_, App>) -> Vec<String> {
    harness
        .state_mut()
        .tabs
        .get_current_tab()
        .and_then(|tab| tab.search.as_ref())
        .map(|search| {
            search
                .chips
                .iter()
                .map(crate::app::search::query::chip_label)
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn search_pills_remove_edit_and_clear_with_mouse_and_keyboard() {
    let _guard = egui_mev_test::snapshot_lock();
    let mut app = fixture(Appearance::Dark, false, false);
    let search = Search {
        depth: 1,
        chips: crate::app::search::query::parse("ext:pdf kind:image -draft").chips,
        ..Default::default()
    };
    let id = app.tabs.get_current_index().expect("tab");
    app.tabs.edit_search(id, Some(&search), true);
    let mut harness = Harness::builder()
        .with_options(egui_mev_test::snapshot_options())
        .with_size(egui::vec2(1100.0, 720.0))
        .build_ui_state(draw, app);
    harness.run_steps(4);
    let all = ["Extension: .pdf", "Type: Image", "Not: draft"];
    assert_eq!(pill_labels(&mut harness), all);

    // The × removes its pill and doesn't open the editor underneath it.
    harness.get_by_label("Remove Extension: .pdf").click();
    harness.run_steps(3);
    assert_eq!(pill_labels(&mut harness), ["Type: Image", "Not: draft"]);
    assert!(harness.query_by_label("Done").is_none(), "no editor opened");

    // Middle-click and the right-click menu remove too.
    harness
        .get_by_label("Type: Image")
        .click_button(egui::PointerButton::Middle);
    harness.run_steps(3);
    assert_eq!(pill_labels(&mut harness), ["Not: draft"]);
    harness.get_by_label("Not: draft").click_secondary();
    harness.run_steps(3);
    harness.get_by_label("Remove").click();
    harness.run_steps(3);
    assert_eq!(pill_labels(&mut harness), Vec::<String>::new());

    // Each removal is one undo step.
    let ctx = harness.ctx.clone();
    for _ in 0..3 {
        harness.state_mut().undo(&ctx, false);
    }
    harness.run_steps(3);
    assert_eq!(pill_labels(&mut harness), all);

    // Keyboard: Backspace selects the last pill, Delete removes it, ←
    // moves, Enter edits and Esc in the editor puts the pill back.
    harness.key_press(egui::Key::Backspace);
    harness.run_steps(2);
    harness.key_press(egui::Key::Delete);
    harness.run_steps(2);
    assert_eq!(
        pill_labels(&mut harness),
        ["Extension: .pdf", "Type: Image"]
    );
    // The neighbour (Type) is selected now; ← then → comes back to it.
    harness.key_press(egui::Key::ArrowLeft);
    harness.run_steps(2);
    harness.key_press(egui::Key::ArrowRight);
    harness.run_steps(2);
    harness.key_press(egui::Key::Enter);
    harness.run_steps(3);
    harness.get_by_label("Image").click();
    harness.run_steps(2);
    assert_eq!(pill_labels(&mut harness), ["Extension: .pdf", "Type: "]);
    harness.key_press(egui::Key::Escape);
    harness.run_steps(3);
    assert!(harness.query_by_label("Done").is_none(), "editor closed");
    assert_eq!(
        pill_labels(&mut harness),
        ["Extension: .pdf", "Type: Image"]
    );

    // "+ Filter → Extension…" edits the existing extension pill; a new
    // "Exclude a word…" pill left blank disappears without an undo step.
    harness.get_by_label("+ Filter").click();
    harness.run_steps(3);
    harness.get_by_label("Exclude a word…").click();
    harness.run_steps(4);
    assert_eq!(
        pill_labels(&mut harness).len(),
        3,
        "blank pill while editing"
    );
    harness.key_press(egui::Key::Escape);
    harness.run_steps(3);
    assert_eq!(
        pill_labels(&mut harness),
        ["Extension: .pdf", "Type: Image"]
    );

    // The clear button empties the field in one undoable step.
    harness.get_by_label("Clear search").click();
    harness.run_steps(3);
    assert_eq!(pill_labels(&mut harness), Vec::<String>::new());
    harness.state_mut().undo(&ctx, false);
    harness.run_steps(3);
    assert_eq!(
        pill_labels(&mut harness),
        ["Extension: .pdf", "Type: Image"]
    );
}

#[test]
fn search_edits_undo_redo_and_back_restores_them() {
    let _guard = egui_mev_test::snapshot_lock();
    let ctx = egui::Context::default();
    let mut app = fixture(Appearance::Dark, false, false);
    let tab_id = app.tabs.get_current_tab().expect("tab").id;
    let chips = |app: &mut App| {
        app.tabs
            .get_tab_by_id(tab_id)
            .and_then(|tab| tab.search.as_ref())
            .map(|search| search.chips.clone())
    };
    app.run_command(&ctx, crate::app::keymap::Command::FocusSearch);
    assert_eq!(chips(&mut app), Some(Vec::new()), "the core opened it");
    let ext = crate::app::search::query::parse("ext:pdf").chips;
    app.tabs.edit_search(
        tab_id,
        Some(&Search {
            chips: ext.clone(),
            ..Search::default()
        }),
        true,
    );
    assert_eq!(chips(&mut app), Some(ext.clone()));
    assert_eq!(
        app.tabs.core_view().undo.as_deref(),
        Some("add filter ext:pdf")
    );

    app.undo(&ctx, false);
    assert_eq!(chips(&mut app), Some(Vec::new()));
    app.undo(&ctx, true);
    assert_eq!(chips(&mut app), Some(ext));

    // Back steps through earlier searches like through folders: before
    // the filter, the folder had no search.
    app.run_command(&ctx, crate::app::keymap::Command::Back);
    assert_eq!(chips(&mut app), None);
}

#[test]
fn invert_filter_toggle_shortcut_and_per_chip_exclude() {
    let _guard = egui_mev_test::snapshot_lock();
    let mut app = fixture(Appearance::Dark, false, false);
    let tab_id = app.tabs.get_current_tab().expect("tab").id;
    app.tabs.edit_search(
        tab_id,
        Some(&Search {
            chips: crate::app::search::query::parse("ext:pdf").chips,
            ..Default::default()
        }),
        true,
    );
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1100.0, 720.0))
        .build_ui_state(draw, app);
    harness.run_steps(6);

    // Filter strip toggle switches Invert -> Inverted and records undo.
    harness.get_by_label("Invert").click();
    harness.run_steps(4);
    assert_eq!(
        harness
            .state_mut()
            .tabs
            .get_tab_by_id(tab_id)
            .and_then(|t| t.search.as_ref())
            .map(|s| s.invert),
        Some(true)
    );
    assert_eq!(
        harness.state().tabs.core_view().undo.as_deref(),
        Some("invert filter")
    );
    harness.get_by_label("Inverted").click();
    harness.run_steps(4);
    assert_eq!(
        harness
            .state_mut()
            .tabs
            .get_tab_by_id(tab_id)
            .and_then(|t| t.search.as_ref())
            .map(|s| s.invert),
        Some(false)
    );

    // Command::InvertFilter toggles invert (bound to Alt+I).
    let ctx = harness.ctx.clone();
    harness
        .state_mut()
        .run_command(&ctx, crate::app::keymap::Command::InvertFilter);
    harness.run_steps(3);
    assert_eq!(
        harness
            .state_mut()
            .tabs
            .get_tab_by_id(tab_id)
            .and_then(|t| t.search.as_ref())
            .map(|s| s.invert),
        Some(true)
    );

    // Opening the `Extension: .pdf` pill editor and toggling "Exclude matching items"
    // turns it into `-ext:pdf` (`Not ext: .pdf`).
    harness.get_by_label("Extension: .pdf").click();
    harness.run_steps(4);
    harness.get_by_label("Exclude matching items").click();
    harness.run_steps(2);
    harness.get_by_label("Done").click();
    harness.run_steps(4);
    let _ = harness.get_by_label("Not ext: .pdf");
    assert_eq!(
        harness
            .state_mut()
            .tabs
            .get_tab_by_id(tab_id)
            .and_then(|t| t.search.as_ref())
            .and_then(|s| s.chips.first())
            .map(crate::app::search::Chip::is_excluded),
        Some(true)
    );

    // Saved search preserves `invert: true`.
    harness.state_mut().open_save_dialog(&ctx);
    let editor = harness.state_mut().saved_editor.take().expect("save dialog");
    harness
        .state_mut()
        .finish_saved_search_editor(&ctx, editor, false);
    let saved = crate::app::saved_searches::saved_list(&harness.state().tabs);
    assert!(saved.searches[0].query.invert);
    assert!(saved.searches[0].summary().contains("(inverted)"));
}

#[test]
fn saved_searches_save_update_delete_and_undo() {
    let _guard = egui_mev_test::snapshot_lock();
    let ctx = egui::Context::default();
    let mut app = fixture(Appearance::Dark, false, false);
    let tab_id = app.tabs.get_current_tab().expect("tab").id;
    app.tabs.edit_search(
        tab_id,
        Some(&Search {
            chips: crate::app::search::query::parse("report ext:pdf").chips,
            ..Default::default()
        }),
        true,
    );
    app.open_save_dialog(&ctx);
    let editor = app.saved_editor.take().expect("save dialog");
    app.finish_saved_search_editor(&ctx, editor, false);
    let saved = crate::app::saved_searches::saved_list(&app.tabs);
    assert_eq!(saved.searches.len(), 1);
    let id = saved.searches[0].id;
    assert_eq!(saved.searches[0].name, "report ext:pdf");
    let search = |app: &mut App| {
        app.tabs
            .get_tab_by_id(tab_id)
            .and_then(|tab| tab.search.clone())
            .expect("search")
    };
    assert_eq!(search(&mut app).saved_from, Some(id));

    // Change the open search, then update the saved one from it.
    let mut changed = search(&mut app);
    changed.chips.push(crate::app::search::Chip::Kind(vec![
        crate::app::search::FileKind::Document,
    ]));
    app.tabs.edit_search(tab_id, Some(&changed), true);
    app.update_saved_from_tab(&ctx);
    let saved = crate::app::saved_searches::saved_list(&app.tabs);
    assert_eq!(saved.searches[0].query.chips.len(), 3);

    app.delete_saved_search(&ctx, id);
    assert_eq!(
        crate::app::saved_searches::saved_list(&app.tabs).searches,
        Vec::new()
    );
    app.undo(&ctx, false);
    let restored = crate::app::saved_searches::saved_list(&app.tabs);
    assert_eq!(restored.searches.len(), 1);
    assert_eq!(restored.searches[0].id, id);
}

#[test]
fn sidebar_sections_collapse_and_reorder() {
    use crate::app::settings::SidebarSection;
    let _guard = egui_mev_test::snapshot_lock();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1100.0, 720.0))
        .build_ui_state(draw, fixture(Appearance::Dark, false, false));
    harness.run_steps(4);
    // The favorites are the core's; the fixture's frames don't follow it.
    let ctx = harness.ctx.clone();
    let app = harness.state_mut();
    app.tabs
        .send_to_core(dirfleet_core::app::Event::AddFavorite {
            path: "/virtual/Starred".into(),
        });
    app.tabs.begin_frame(&ctx);
    Locations::mirror(&ctx, &app.tabs.core_view().favorites);
    harness.run_steps(4);
    let top = |harness: &Harness<'_, App>, label: &str| harness.get_by_label(label).rect().top();
    assert!(top(&harness, "Favorites") < top(&harness, "Locations"));

    harness.get_by_label("Locations").click();
    harness.run_steps(4);
    assert!(
        harness
            .state()
            .is_section_collapsed(SidebarSection::Locations)
    );
    assert!(harness.query_by_label("Downloads").is_none());
    harness.get_by_label("Locations").click();
    harness.run_steps(4);
    assert!(harness.query_by_label("Downloads").is_some());

    harness
        .state_mut()
        .tabs
        .send_to_core(dirfleet_core::app::Event::MoveSidebarSection {
            section: SidebarSection::Locations,
            to: SidebarSection::Favorites,
        });
    harness.run_steps(4);
    assert!(top(&harness, "Locations") < top(&harness, "Favorites"));
}

#[test]
fn saved_search_sidebar_and_editor_snapshots() {
    let _guard = egui_mev_test::snapshot_lock();
    let mut snapshots = egui_kittest::SnapshotResults::new();
    let mut harness = Harness::builder()
        .with_options(egui_mev_test::snapshot_options())
        .with_size(egui::vec2(1100.0, 720.0))
        .build_ui_state(draw, fixture(Appearance::Dark, false, false));
    harness.run_steps(4);
    let ctx = harness.ctx.clone();
    // The core keeps the saved searches.
    for saved in [
        dirfleet_core::search::saved::SavedSearch {
            id: 1,
            name: "Invoices".into(),
            query: Search {
                chips: crate::app::search::query::parse("invoice ext:pdf modified:year").chips,
                ..Default::default()
            },
            scope: crate::app::search::SavedScope::CurrentFolder,
        },
        dirfleet_core::search::saved::SavedSearch {
            id: 2,
            name: "Big videos".into(),
            query: Search {
                chips: crate::app::search::query::parse("kind:video size:>1gb").chips,
                depth: 4,
                ..Default::default()
            },
            scope: crate::app::search::SavedScope::Favorites,
        },
    ] {
        harness
            .state_mut()
            .tabs
            .send_to_core(dirfleet_core::app::Event::PutSavedSearch {
                saved: dirfleet_core::app::SharedSavedSearch(saved),
                attach: None,
                run: None,
            });
    }
    harness.run_steps(8);
    snapshots.add(harness.try_snapshot("dirfleet_saved_searches_sidebar"));
    harness.state_mut().open_edit_dialog(&ctx, 1);
    harness.run_steps(8);
    let _ = harness.get_by_label("Save and run");
    snapshots.add(harness.try_snapshot("dirfleet_saved_search_editor"));
    discard_queued(&mut harness);
    snapshots.unwrap();
}

/// Dragging across empty space selects the items in the rectangle, in
/// both views, and Ctrl-dragging adds to the selection.
#[test]
fn dragging_on_empty_space_selects_items() {
    let _guard = egui_mev_test::snapshot_lock();
    for grid in [false, true] {
        let mut harness = Harness::builder()
            .with_size(egui::vec2(1100.0, 720.0))
            .build_ui_state(draw, fixture(Appearance::Dark, grid, false));
        harness.run_steps(6);
        let selected = |harness: &mut Harness<'_, App>| {
            let tab = harness.state_mut().tabs.get_current_tab().expect("tab");
            tab.selection.rows().collect::<Vec<_>>()
        };
        // From empty space at the bottom right, up over every item.
        harness.drag_at(egui::pos2(1060.0, 600.0));
        harness.run_steps(2);
        harness.hover_at(egui::pos2(700.0, 400.0));
        harness.run_steps(2);
        harness.hover_at(egui::pos2(230.0, 70.0));
        harness.run_steps(2);
        assert_eq!(
            selected(&mut harness),
            [0, 1, 2, 3],
            "while dragging, grid {grid}"
        );
        harness.drop_at(egui::pos2(230.0, 70.0));
        harness.run_steps(2);
        assert_eq!(
            selected(&mut harness),
            [0, 1, 2, 3],
            "after the drop, grid {grid}"
        );

        // A click on empty space clears it again.
        harness.drag_at(egui::pos2(1060.0, 600.0));
        harness.drop_at(egui::pos2(1060.0, 600.0));
        harness.run_steps(2);
        assert!(
            selected(&mut harness).is_empty(),
            "click clears, grid {grid}"
        );
    }
}

/// Sends the core the events drawing scheduled, as `drain_command_queue`
/// does (the fixture's frames don't), dropping every other action.
fn send_queued_core_events(harness: &mut Harness<'_, App>) {
    while let Some(action) = crate::app::commands::pop(&harness.ctx) {
        if let ActionToPerform::CoreEvent(event) = action {
            harness.state_mut().tabs.send_to_core(*event);
        }
    }
}

/// The header's menu shows extra columns, and dragging a column's edge
/// resizes it; both are kept by the core.
#[test]
fn list_columns_can_be_added_and_resized() {
    let _guard = egui_mev_test::snapshot_lock();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1100.0, 720.0))
        .build_ui_state(draw, fixture(Appearance::Dark, false, false));
    harness.run_steps(6);
    let columns =
        |harness: &Harness<'_, App>| harness.state().tabs.core_view().list_columns.clone();
    assert!(harness.query_by_label("Kind").is_none());
    harness
        .get_by_label("Modified")
        .click_button(egui::PointerButton::Secondary);
    harness.run_steps(2);
    harness.get_by_label("Kind").click();
    harness.run_steps(1);
    send_queued_core_events(&mut harness);
    harness.run_steps(3);
    assert!(columns(&harness).is_shown(crate::app::dock::Column::Kind));
    assert!(
        harness.query_by_label("Kind").is_some(),
        "Kind header shown"
    );

    // Drag the left edge of the Modified column 60 points to the left.
    let modified = harness.get_by_label("Modified").rect();
    let edge = egui::pos2(
        modified.left() - crate::app::dock::CELL_PADDING,
        modified.center().y,
    );
    harness.hover_at(edge);
    harness.run_steps(1);
    harness.drag_at(edge);
    harness.run_steps(1);
    for step in 1..=6 {
        harness.hover_at(edge - egui::vec2(10.0 * step as f32, 0.0));
        harness.run_steps(1);
        send_queued_core_events(&mut harness);
    }
    harness.drop_at(edge - egui::vec2(60.0, 0.0));
    harness.run_steps(2);
    send_queued_core_events(&mut harness);
    let width = columns(&harness).width(crate::app::dock::Column::Modified);
    assert!(
        width > crate::app::dock::Column::Modified.default_width() + 40.0,
        "Modified is {width} wide"
    );
    harness
        .state_mut()
        .tabs
        .send_to_core(dirfleet_core::app::Event::ResetColumns);
}

// ── Top bar: layout, targets, names and contrast ─────────────────────────

/// Folders the top bar is checked with: deep, Unicode, a volume and Home.
fn bar_paths() -> Vec<PathBuf> {
    let mut paths = vec![
        PathBuf::from(
            "/virtual/Clients/Acme Corp/2026/Q3/Projects/Website Redesign/Assets/Images/Hero/Exports/Retina/Final",
        ),
        PathBuf::from("/virtual/Zdjęcia 📷/Ünïcødé — naïve café 🎉"),
        PathBuf::from("/Volumes/Backup SSD/Projects/2026"),
    ];
    if let Some(dirs) = directories::UserDirs::new() {
        paths.push(dirs.home_dir().to_path_buf());
    }
    paths
}

/// The fixture at `path`, optionally searching.
fn bar_app(path: &Path, search: bool) -> App {
    let mut app = fixture(Appearance::Light, false, false);
    let tab = app.tabs.get_current_tab().expect("tab");
    let id = tab.id;
    let listing = std::sync::Arc::clone(&tab.rows.listing);
    crate::app::core_link::show_virtual_folder(path, listing);
    app.tabs.send_to_core(dirfleet_core::app::Event::Navigate {
        tab: id.number(),
        path: path.to_string_lossy().into_owned(),
    });
    // egui shows the folder as the core does.
    let _ = app.tabs.take_follows();
    let tab = app.tabs.get_tab_by_id(id).expect("tab");
    tab.current_path = CurrentPath::One(path.to_path_buf());
    tab.top_display_path.build(path);
    if search {
        app.tabs.edit_search(
            id,
            Some(&Search {
                value: "invoice".into(),
                depth: 4,
                chips: crate::app::search::query::parse("ext:pdf").chips,
                ..Default::default()
            }),
            true,
        );
    }
    app
}

fn bar_harness(path: &Path, search: bool, fluent: bool, width: f32) -> Harness<'static, App> {
    let builder = Harness::builder().with_size(egui::vec2(width, 420.0));
    let app = bar_app(path, search);
    let mut harness = if fluent {
        builder.build_ui_state(draw_fluent, app)
    } else {
        builder.build_ui_state(draw, app)
    };
    harness.run_steps(12);
    harness
}

/// The controls of the bars above the file list: (role, name, rect).
fn bar_controls(harness: &Harness<'_, App>) -> Vec<(String, String, egui::Rect)> {
    use egui::accesskit::Role;
    use egui_kittest::kittest::NodeT as _;
    let nodes: Vec<_> = harness
        .root()
        .children_recursive()
        .filter(|node| node.accesskit_node().bounding_box().is_some())
        .collect();
    // The list's header row starts where the bars end.
    let list_top = nodes
        .iter()
        .filter(|node| {
            let ak = node.accesskit_node();
            ak.label()
                .or_else(|| ak.value())
                .is_some_and(|text| text.starts_with("Name"))
        })
        .map(|node| node.rect().top())
        .fold(f32::INFINITY, f32::min);
    nodes
        .iter()
        .filter(|node| {
            matches!(
                node.accesskit_node().role(),
                Role::Button
                    | Role::CheckBox
                    | Role::RadioButton
                    | Role::ComboBox
                    | Role::TextInput
            )
        })
        .map(|node| {
            let ak = node.accesskit_node();
            (
                format!("{:?}", ak.role()),
                ak.label().unwrap_or_default(),
                node.rect(),
            )
        })
        .filter(|(_, _, rect)| {
            // egui_dock also exposes its add-tab control when it is
            // clipped to nothing; it is not a visible target then.
            rect.top() < list_top && rect.width() > 0.0 && rect.height() > 0.0
        })
        .collect()
}

#[test]
fn top_bar_fits_at_minimum_width() {
    let _guard = egui_mev_test::snapshot_lock();
    for fluent in [false, true] {
        for width in [480.0, 800.0] {
            for path in bar_paths() {
                for search in [false, true] {
                    let harness = bar_harness(&path, search, fluent, width);
                    let controls = bar_controls(&harness);
                    let at = format!("{} at {width}px, fluent {fluent}", path.display());
                    for (i, (_, a, ra)) in controls.iter().enumerate() {
                        assert!(
                            ra.left() >= -0.5 && ra.right() <= width + 0.5,
                            "{a:?} leaves the window ({at})"
                        );
                        for (_, b, rb) in &controls[i + 1..] {
                            let overlap = ra.intersect(*rb);
                            // The path field holds its crumbs, which is not
                            // an overlap.
                            let nested = ra.contains_rect(*rb) || rb.contains_rect(*ra);
                            assert!(
                                overlap.width() <= 1.0 || overlap.height() <= 1.0 || nested,
                                "{a:?} overlaps {b:?} ({at})"
                            );
                        }
                    }
                    while crate::app::commands::pop(&harness.ctx).is_some() {}
                }
            }
        }
    }
}

#[test]
fn top_bar_targets_are_large_enough() {
    let _guard = egui_mev_test::snapshot_lock();
    // WCAG 2.5.8: at least 24 by 24.
    for fluent in [false, true] {
        for path in bar_paths() {
            let harness = bar_harness(&path, true, fluent, 1024.0);
            for (role, name, rect) in bar_controls(&harness) {
                if role == "TextInput" {
                    // The search text sits inside the larger field.
                    continue;
                }
                assert!(
                    rect.width() >= 24.0 - 0.5 && rect.height() >= 24.0 - 0.5,
                    "{role} {name:?} is {:.0}x{:.0} ({})",
                    rect.width(),
                    rect.height(),
                    path.display()
                );
            }
            while crate::app::commands::pop(&harness.ctx).is_some() {}
        }
    }
}

#[test]
fn top_bar_controls_are_named() {
    let _guard = egui_mev_test::snapshot_lock();
    let private_use = |c: char| ('\u{E000}'..='\u{F8FF}').contains(&c);
    for fluent in [false, true] {
        for width in [480.0, 1024.0] {
            for path in bar_paths() {
                let harness = bar_harness(&path, true, fluent, width);
                for (role, name, rect) in bar_controls(&harness) {
                    assert!(
                        !name.trim().is_empty() && !name.chars().any(private_use),
                        "{role} at x={:.0} is named {name:?} ({}, {width}px)",
                        rect.left(),
                        path.display()
                    );
                }
                while crate::app::commands::pop(&harness.ctx).is_some() {}
            }
        }
    }
}

#[test]
fn top_bar_names_hidden_folders_and_marks_the_shown_panels() {
    let _guard = egui_mev_test::snapshot_lock();
    let deep = &bar_paths()[0];
    // Wide enough for the whole path: no "…".
    let harness = bar_harness(deep, false, false, 2560.0);
    assert!(harness.query_by_label("Acme Corp").is_some());
    assert!(
        harness
            .query_by_role_and_label(egui::accesskit::Role::Button, "Final")
            .is_some()
    );
    assert!(harness.query_by_label("Folders in Retina").is_some());
    // Narrower: the middle collapses, the nearest parents stay.
    let harness = bar_harness(deep, false, false, 1024.0);
    assert!(harness.query_by_label("Acme Corp").is_none());
    assert!(harness.query_by_label("Retina").is_some());
    assert!(
        harness
            .query_by_role_and_label(egui::accesskit::Role::Button, "Final")
            .is_some()
    );
    let more = harness
        .get_all_by(|node| node.label().is_some_and(|l| l.ends_with("more folders")))
        .count();
    assert_eq!(more, 1);
    // The panel toggles live in More and show what is on screen: below
    // 800px the sidebar is hidden whatever the preference.
    for (width, shown) in [(1100.0, true), (640.0, false)] {
        let mut harness = bar_harness(deep, false, false, width);
        assert!(harness.query_by_label("Toggle sidebar").is_none());
        harness.get_by_label("More actions").click();
        harness.run_steps(2);
        // Menu entries carry their shortcut in the name.
        let toggle = harness.get_by(|node| {
            node.label()
                .is_some_and(|l| l.starts_with("Toggle sidebar"))
        });
        let node = egui_kittest::kittest::NodeT::accesskit_node(&toggle);
        let on = node.is_selected() == Some(true)
            || node.toggled() == Some(egui::accesskit::Toggled::True);
        assert_eq!(on, shown, "sidebar at {width}px: {node:?}");
    }
}

#[test]
fn theme_tokens_meet_contrast() {
    fn linear(c: u8) -> f64 {
        let c = f64::from(c) / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    }
    fn contrast(a: egui::Color32, b: egui::Color32) -> f64 {
        let lum = |c: egui::Color32| {
            0.2126f64.mul_add(
                linear(c.r()),
                0.7152f64.mul_add(linear(c.g()), 0.0722 * linear(c.b())),
            )
        };
        let (a, b) = (lum(a), lum(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }
    for fluent in [false, true] {
        let ctx = egui::Context::default();
        ui::configure_test(&ctx, fluent);
        for dark in [false, true] {
            let p = egui_mev_theme::Theme::of(&ctx).palette(dark);
            let at = format!("fluent {fluent}, dark {dark}");
            assert!(contrast(p.text, p.toolbar_bg) >= 4.5, "text ({at})");
            assert!(
                contrast(p.text_weak, p.toolbar_bg) >= 4.5,
                "secondary text ({at})"
            );
            assert!(
                contrast(p.text_weak, p.card_bg) >= 4.5,
                "secondary on fields ({at})"
            );
            assert!(contrast(p.accent, p.toolbar_bg) >= 3.0, "focus ring ({at})");
        }
    }
}

#[test]
fn toolbar_search_field_opens_takes_typing_and_closes_with_escape() {
    let _guard = egui_mev_test::snapshot_lock();
    let mut harness = bar_harness(&bar_paths()[0], false, false, 1100.0);
    let ctx = harness.ctx.clone();
    let run_queued = |harness: &mut Harness<'_, App>| {
        while let Some(action) = crate::app::commands::pop(&ctx) {
            harness.state_mut().handle_action(&ctx, action);
        }
        harness.run_steps(2);
    };
    let search = |harness: &mut Harness<'_, App>| {
        harness
            .state_mut()
            .tabs
            .get_current_tab()
            .expect("tab")
            .search
            .clone()
    };
    // Focusing the idle field in the bar opens the search there.
    harness.get_by_label("Search").click();
    harness.run_steps(2);
    run_queued(&mut harness);
    assert!(search(&mut harness).is_some());
    assert!(harness.query_by_label("+ Filter").is_some());
    harness.get_by_label("Search").type_text("notes");
    harness.run_steps(2);
    run_queued(&mut harness);
    assert_eq!(search(&mut harness).expect("open").value, "notes");
    // Esc clears the text, then closes.
    harness.key_press(egui::Key::Escape);
    harness.run_steps(2);
    run_queued(&mut harness);
    assert_eq!(search(&mut harness).expect("still open").value, "");
    harness.key_press(egui::Key::Escape);
    harness.run_steps(2);
    run_queued(&mut harness);
    assert!(search(&mut harness).is_none());
    assert!(harness.query_by_label("+ Filter").is_none());
}

#[test]
fn breadcrumbs_keep_their_size_when_hovered() {
    let _guard = egui_mev_test::snapshot_lock();
    for fluent in [false, true] {
        let mut harness = bar_harness(&bar_paths()[0], false, fluent, 1100.0);
        let rects = |harness: &Harness<'_, App>| {
            ["Exports", "Folders in Exports", "Retina", "Final"].map(|label| {
                harness
                    .get_by_role_and_label(egui::accesskit::Role::Button, label)
                    .rect()
            })
        };
        let before = rects(&harness);
        for label in ["Exports", "Folders in Exports", "Retina"] {
            harness.get_by_label(label).hover();
            harness.run_steps(2);
            assert_eq!(
                rects(&harness),
                before,
                "hovering {label} (fluent {fluent})"
            );
        }
    }
}

/// A crumb's menu lists the folder's subfolders, read by the core rather
/// than on the frame that opens the menu.
#[test]
fn a_crumb_s_menu_lists_the_subfolders_the_core_read() {
    let _guard = egui_mev_test::snapshot_lock();
    let root = std::env::temp_dir().join(format!("dirfleet_crumb_menu_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let here = root.join("Parent").join("Here");
    for folder in [&here, &root.join("Parent").join("Sibling")] {
        std::fs::create_dir_all(folder).expect("creates");
    }
    std::fs::write(root.join("Parent").join("a file.txt"), "x").expect("writes");
    let mut harness = bar_harness(&here, false, false, 1100.0);
    assert!(!has_label(&harness, "Sibling"));

    // What making the fixture queued (going to its first folder) is not
    // for this test: only the menu's own request is to run.
    discard_queued(&mut harness);
    harness.get_by_label("Folders in Parent").click();
    let ctx = harness.ctx.clone();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    // The menu asks through the command queue, and the core answers from
    // another thread: frames until the answer shows.
    while !has_label(&harness, "Sibling") {
        assert!(
            std::time::Instant::now() < deadline,
            "the menu never listed the subfolders"
        );
        harness.run_steps(1);
        harness.state_mut().drain_command_queue(&ctx);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(
        !has_label(&harness, "a file.txt"),
        "only folders are listed"
    );
    let _ = std::fs::remove_dir_all(root);
}

/// Items dropped onto a folder wait for confirmation, and Esc leaves them
/// where they were. The delete dialog uses the same button row.
#[test]
fn dropping_items_on_a_folder_asks_first() {
    let _guard = egui_mev_test::snapshot_lock();
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut snapshots = egui_kittest::SnapshotResults::new();
    let mut harness = Harness::builder()
        .with_options(egui_mev_test::snapshot_options())
        .with_size(egui::vec2(1100.0, 720.0))
        .build_ui_state(draw_fluent, fixture(Appearance::Dark, false, false));
    harness.run_steps(12);
    let ctx = harness.ctx.clone();
    harness.state_mut().drop_transfer(
        &ctx,
        vec![PathBuf::from("/virtual/Projects/DirFleet/Design notes.txt")],
        PathBuf::from("/virtual/Documents"),
        true,
    );
    harness.run_steps(4);
    assert_eq!(
        harness.state().display_modal,
        Some(ModalWindow::ConfirmDrop)
    );
    let _ = harness.get_by_label("Move");
    let _ = harness.get_by_label("Copy");
    #[cfg(windows)]
    snapshots.add(harness.try_snapshot("fluent_confirm_drop"));
    discard_queued(&mut harness);
    harness.key_press(egui::Key::Escape);
    harness.run_steps(2);
    assert!(harness.state().pending_drop.is_none());
    let queued: Vec<_> = std::iter::from_fn(|| crate::app::commands::pop(&ctx)).collect();
    assert!(
        queued
            .iter()
            .any(|action| matches!(action, ActionToPerform::CloseActiveModalWindow))
    );
    assert!(
        harness.state().tabs.core_view().operations.is_empty(),
        "nothing was moved: {queued:?}"
    );

    harness.state_mut().pending_delete = file_ops::PendingDelete {
        paths: vec![PathBuf::from("/virtual/Projects/DirFleet/Design notes.txt")],
        removal: file_ops::Removal::Delete,
    };
    harness.state_mut().display_modal = Some(ModalWindow::ConfirmDelete);
    harness.run_steps(4);
    let _ = harness.get_by_label("Delete");
    #[cfg(windows)]
    snapshots.add(harness.try_snapshot("fluent_confirm_delete"));
    discard_queued(&mut harness);
    snapshots.unwrap();
}

/// Dropping items into the folder they already live in does nothing; in a
/// mixed drop only the items from elsewhere are offered.
#[test]
fn dropping_items_into_their_own_folder_does_nothing() {
    let _guard = egui_mev_test::snapshot_lock();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1100.0, 720.0))
        .build_ui_state(draw_fluent, fixture(Appearance::Dark, false, false));
    harness.run_steps(12);
    let ctx = harness.ctx.clone();
    let here = PathBuf::from("/virtual/Projects/DirFleet/Design notes.txt");
    let elsewhere = PathBuf::from("/virtual/Documents/Budget.xlsx");
    harness.state_mut().drop_transfer(
        &ctx,
        vec![here.clone()],
        PathBuf::from("/virtual/Projects/DirFleet"),
        true,
    );
    harness.run_steps(4);
    assert_eq!(harness.state().display_modal, None);
    assert!(harness.state().pending_drop.is_none());
    let queued: Vec<_> = std::iter::from_fn(|| crate::app::commands::pop(&ctx)).collect();
    assert!(
        harness.state().tabs.core_view().operations.is_empty(),
        "nothing was moved: {queued:?}"
    );

    harness.state_mut().drop_transfer(
        &ctx,
        vec![here, elsewhere.clone()],
        PathBuf::from("/virtual/Projects/DirFleet"),
        true,
    );
    harness.run_steps(4);
    assert_eq!(
        harness.state().display_modal,
        Some(ModalWindow::ConfirmDrop)
    );
    assert_eq!(
        harness
            .state()
            .pending_drop
            .as_ref()
            .map(|p| p.srcs.clone()),
        Some(vec![elsewhere])
    );
}

/// Runs frames until `done`, reporting what the plugins were doing if never.
#[cfg(unix)]
fn wait(
    harness: &mut Harness<'_, App>,
    what: &str,
    mut done: impl FnMut(&Harness<'_, App>) -> bool,
) {
    for _ in 0..1500 {
        harness.step();
        if done(harness) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let view = harness.state().tabs.core_view();
    panic!(
        "timed out waiting for {what}; plugins: {:?}, finished jobs: {:?}, form: {:?}, results: {:?}, running: {}",
        view.plugins
            .plugins
            .iter()
            .map(|plugin| (&plugin.id, &plugin.status))
            .collect::<Vec<_>>(),
        view.plugin_finished_jobs,
        view.plugin_form.as_ref().map(|form| &form.title),
        view.plugin_results.as_ref().map(|results| &results.title),
        view.plugin_jobs.len(),
    );
}

/// A harness running the real app loop: queue, core and modals.
#[cfg(unix)]
fn plugin_harness(app: App) -> Harness<'static, App> {
    Harness::builder()
        .with_size(egui::vec2(1000.0, 700.0))
        // Fast enough for two clicks to make a double-click.
        .with_step_dt(1.0 / 60.0)
        .build_ui_state(
            |root, app: &mut App| {
                let ctx = root.ctx().clone();
                let id = egui::Id::unique("fonts_set");
                if !ctx.data(|data| data.get_temp::<bool>(id).unwrap_or(false)) {
                    ui::configure_test(&ctx, false);
                    ctx.data_mut(|data| data.insert_temp(id, true));
                    return;
                }
                app.drain_command_queue(&ctx);
                // What the app itself draws, so a dialog only appears when
                // the app would really show it.
                app.render_window(root);
                ctx.request_repaint();
            },
            app,
        )
}

/// A plugin of the user's: its id, `plugin.toml` and `main.lua`.
#[cfg(unix)]
type UserPlugin<'a> = (&'a str, &'a str, &'a str);

/// The app on `dir`, keeping its state in `state`: the bundled plugins and
/// `user`'s, written into the plugins folder there, allowed and turned on.
/// Returns once every plugin that is on runs.
#[cfg(unix)]
fn plugins_app(state: &Path, dir: &Path, user: &[UserPlugin<'_>]) -> Harness<'static, App> {
    let _ = std::fs::remove_dir_all(state);
    std::fs::create_dir_all(state).expect("creates");
    for (id, manifest, code) in user {
        let folder = state.join("plugins").join(id);
        std::fs::create_dir_all(&folder).expect("creates");
        std::fs::write(folder.join("plugin.toml"), manifest).expect("writes");
        std::fs::write(folder.join("main.lua"), code).expect("writes");
    }
    let core = crate::app::core_link::CoreLink::starting(
        Some(state.join("state.json")),
        None,
        Some(dir.to_path_buf()),
    );
    let mut tabs = Workspace::started(core, dir);
    tabs.focused = true;
    let mut harness = plugin_harness(App {
        tabs,
        ..Default::default()
    });
    let found = |harness: &Harness<'_, App>, id: &str| {
        harness
            .state()
            .tabs
            .core_view()
            .plugins
            .plugins
            .iter()
            .any(|plugin| plugin.id == id)
    };
    wait(&mut harness, "the plugins to be found", |harness| {
        found(harness, "io.github.leinnan.folder-usage")
            && user.iter().all(|(id, ..)| found(harness, id))
    });
    for (id, ..) in user {
        let app = harness.state_mut();
        app.tabs
            .send_to_core(dirfleet_core::app::Event::ApprovePlugin {
                id: (*id).to_owned(),
            });
        app.tabs
            .send_to_core(dirfleet_core::app::Event::SetPluginEnabled {
                id: (*id).to_owned(),
                enabled: true,
            });
    }
    wait(&mut harness, "the plugins to start", |harness| {
        let plugins = &harness.state().tabs.core_view().plugins.plugins;
        plugins
            .iter()
            .filter(|plugin| plugin.enabled)
            .all(|plugin| plugin.status == "Running")
            && user.iter().all(|(id, ..)| {
                plugins
                    .iter()
                    .any(|plugin| plugin.id == *id && plugin.enabled)
            })
    });
    harness
}

/// Where a test keeping its files in `base` keeps the app's state.
#[cfg(unix)]
fn state_beside(base: &Path) -> PathBuf {
    PathBuf::from(format!("{}_state", base.display()))
}

/// Runs `action` on the active tab's folder, as a menu does.
#[cfg(unix)]
fn run_action(harness: &mut Harness<'_, App>, action: &str) {
    let tab = harness.state().tabs.get_tab_ids()[0].number();
    run_action_in(harness, tab, action);
}

#[cfg(unix)]
fn run_action_in(harness: &mut Harness<'_, App>, tab: u32, action: &str) {
    harness
        .state_mut()
        .tabs
        .send_to_core(dirfleet_core::app::Event::RunPluginAction {
            tab,
            action: action.to_owned(),
        });
    settle(harness);
}

/// The tabs showing `path`.
#[cfg(unix)]
fn tabs_at(harness: &Harness<'_, App>, path: &Path) -> Vec<u32> {
    let tabs = &harness.state().tabs;
    tabs.get_tab_ids()
        .into_iter()
        .filter(|&id| {
            tabs.core_path(id)
                .and_then(CurrentPath::single_path)
                .as_deref()
                == Some(path)
        })
        .map(dirfleet_core::TabId::number)
        .collect()
}

#[cfg(unix)]
fn results_shown<'a>(
    harness: &'a Harness<'_, App>,
) -> Option<&'a dirfleet_core::app::PluginResultsView> {
    harness.state().tabs.core_view().plugin_results.as_ref()
}

#[cfg(unix)]
fn jobs_running(harness: &Harness<'_, App>) -> usize {
    harness.state().tabs.core_view().plugin_jobs.len()
}

/// Actions from the Commands window that open a form must leave it open,
/// both a results dialog and a form Lua builds.
#[cfg(unix)]
#[test]
fn commands_window_opens_plugin_forms() {
    let _guard = egui_mev_test::snapshot_lock();
    let base = fixture_base("palette");
    std::fs::write(
        base.join("Cargo.toml"),
        "[package]\nname = \"palette\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .expect("writes");
    let state = state_beside(&base);
    let mut harness = plugins_app(&state, &base, &[]);
    let id = harness.state().tabs.get_tab_ids()[0];

    for (action, label) in [
        (
            "io.github.leinnan.folder-usage.scan",
            "Rust projects anywhere below",
        ),
        ("io.github.leinnan.rust-clean.clear_target", "Close"),
    ] {
        let mut found = None;
        wait(&mut harness, "the palette's plugin actions", |harness| {
            found = harness.state().tabs.shown_in_core(id).and_then(|shown| {
                shown
                    .palette_plugin_actions
                    .iter()
                    .find(|view| view.id == action)
                    .cloned()
            });
            found.is_some()
        });
        let view = found.expect("in the palette");
        harness.state_mut().open_palette();
        harness
            .state_mut()
            .tabs
            .send_to_core(dirfleet_core::app::Event::SetPaletteText {
                text: view.title.clone(),
            });
        settle(&mut harness);
        let row = harness
            .state()
            .tabs
            .core_view()
            .palette
            .as_ref()
            .and_then(|palette| {
                palette.items.iter().position(|item| {
                    item.target == dirfleet_core::app::PaletteTarget::PluginAction(view.id.clone())
                })
            })
            .expect("offered");
        for _ in 0..row {
            harness.key_press(egui::Key::ArrowDown);
            harness.run_steps(1);
        }
        harness.key_press(egui::Key::Enter);
        wait(&mut harness, action, |harness| {
            harness.state().display_modal.is_some()
                && harness.state().display_modal != Some(ModalWindow::Commands)
                && harness.query_by_label(label).is_some()
        });
        let app = harness.state_mut();
        app.tabs
            .send_to_core(dirfleet_core::app::Event::CancelPluginForm);
        app.tabs
            .send_to_core(dirfleet_core::app::Event::HidePluginResults);
        app.display_modal = None;
        settle(&mut harness);
    }
    finish_plugins(harness);
    let _ = std::fs::remove_dir_all(&base);
    let _ = std::fs::remove_dir_all(&state);
}

/// A plugin whose job shows its option and folder, then runs until the file
/// `finish` exists in that folder, so a test decides how long it takes.
#[cfg(unix)]
const SLOW_MANIFEST: &str = r#"
api_version = 1
id = "test.slow"
name = "Slow"
version = "1.0.0"
author = "Test"
permissions = ["fs.read"]

[activation]
always = true

[[action]]
id = "scan"
title = "Slow…"
targets = { kind = "current_dir" }
form = "static"
mode = "job"
results = true

[[action.field]]
id = "mode"
type = "radio"
options = [["first", "First option"], ["second", "Second option"]]
default = "first"

[[action]]
id = "refresh"
title = "Refresh"
palette = false
targets = { kind = "current_dir" }
mode = "job"

[[action]]
id = "confirm"
title = "Confirm"
palette = false
targets = { kind = "current_dir" }
form = "static"
mode = "job"

[[action.field]]
id = "sure"
type = "bool"
label = "Sure about it"
"#;

#[cfg(unix)]
const SLOW_CODE: &str = r#"
local M = { actions = {} }
local function show(ctx, values, stage, progress)
  dirfleet.app.show_table({
    title = "Slow",
    progress = progress,
    refresh_action = "refresh",
    columns = { { id = "name", label = "Name" }, { id = "size", label = "Bytes", kind = "size" } },
    rows = {
      { path = ctx.dir, cells = { name = values.mode .. " " .. stage .. " " .. dirfleet.path.name(ctx.dir), size = 2147483648 },
        menu = { { label = "Do it…", action = "test.slow.confirm", danger = true, busy = "Doing it…", title = "Do it?" } } },
      { path = dirfleet.path.join(ctx.dir, "sub"), cells = { name = "other", size = 1048576 },
        menu = { { label = "Do it…", action = "test.slow.confirm", danger = true, busy = "Doing it…" } } },
    },
    sort = { column = "size", descending = true },
  })
end
M.actions.scan = {
  run = function(ctx, values)
    show(ctx, values, "partial", "Scanning 1 of 2")
    while not dirfleet.fs.exists(dirfleet.path.join(ctx.dir, "finish")) do
      if dirfleet.job.cancelled() then
        return { skipped = true }
      end
    end
    show(ctx, values, "done")
  end,
}
M.actions.confirm = {
  run = function(ctx)
    while not dirfleet.fs.exists(dirfleet.path.join(ctx.dir, "release")) do
      if dirfleet.job.cancelled() then
        return { skipped = true }
      end
    end
    if dirfleet.fs.exists(dirfleet.path.join(ctx.dir, "fail")) then
      return { error = "boom" }
    end
  end,
}
M.actions.refresh = {
  run = function(ctx)
    dirfleet.app.update_table_row({ path = ctx.dir, cells = { size = 3072 } })
  end,
}
return M
"#;

/// The app with the slow plugin running on the folder `one`.
#[cfg(unix)]
fn slow_harness(name: &str) -> (Harness<'static, App>, PathBuf, PathBuf) {
    let base = fixture_base(name);
    let one = base.join("one");
    std::fs::create_dir_all(&one).expect("creates");
    let harness = plugins_app(
        &base.join("state"),
        &one,
        &[("test.slow", SLOW_MANIFEST, SLOW_CODE)],
    );
    (harness, base, one)
}

#[cfg(unix)]
fn open_slow(harness: &mut Harness<'_, App>) {
    run_action(harness, "test.slow.scan");
    wait(harness, "the results dialog", |harness| {
        harness.state().display_modal == Some(ModalWindow::PluginResults)
    });
    settle(harness);
}

/// Ends a test with running plugins: nothing they still had going may reach
/// the next test, since the command queue is shared.
#[cfg(unix)]
fn finish_plugins(mut harness: Harness<'static, App>) {
    let jobs: Vec<u64> = harness
        .state()
        .tabs
        .core_view()
        .plugin_jobs
        .iter()
        .map(|job| job.id)
        .collect();
    for id in jobs {
        harness
            .state_mut()
            .tabs
            .send_to_core(dirfleet_core::app::Event::CancelPluginJob { id });
    }
    jobs_end(&mut harness);
    drop(harness);
}

/// Clicks a status bar item once it has stopped moving: closing a dialog
/// refreshes the file list, and "Loading…" pushes the items along meanwhile.
#[cfg(unix)]
fn click_status_item(harness: &mut Harness<'_, App>, label: &str) {
    wait(harness, "the file list to settle", |harness| {
        harness
            .state()
            .tabs
            .tabs()
            .all(|tab| !tab.load.is_loading())
    });
    settle(harness);
    harness.get_by_label_contains(label).click();
    settle(harness);
}

/// The running job's link in the status bar, back to its results.
#[cfg(unix)]
fn click_job(harness: &mut Harness<'_, App>) {
    let title = harness.state().tabs.core_view().plugin_jobs[0]
        .title
        .clone();
    wait(harness, "the file list to settle", |harness| {
        harness
            .state()
            .tabs
            .tabs()
            .all(|tab| !tab.load.is_loading())
    });
    settle(harness);
    harness
        .get_by_role_and_label(egui::accesskit::Role::Link, &title)
        .click();
    settle(harness);
}

/// Lets a dialog finish moving during its first frames, or anything queued land.
#[cfg(unix)]
fn settle(harness: &mut Harness<'_, App>) {
    for _ in 0..6 {
        harness.step();
    }
}

#[cfg(unix)]
fn click_run(harness: &mut Harness<'_, App>, button: &str, row: &str) {
    harness.get_by_label(button).click();
    wait(harness, row, |harness| {
        harness.query_by_label_contains(row).is_some()
    });
    settle(harness);
}

#[cfg(unix)]
fn jobs_end(harness: &mut Harness<'_, App>) {
    wait(harness, "the job to end", |harness| {
        jobs_running(harness) == 0
    });
    settle(harness);
}

/// Results show as they arrive, in the dialog with the options, with no other
/// window needed. Hiding leaves the job running and the status bar comes back.
#[cfg(unix)]
#[test]
fn results_dialog_runs_in_the_background() {
    let _guard = egui_mev_test::snapshot_lock();
    let (mut harness, base, one) = slow_harness("background");

    open_slow(&mut harness);
    assert!(harness.query_by_label("First option").is_some());
    assert!(
        harness.query_by_label("Stop").is_none(),
        "nothing to stop yet"
    );
    click_run(&mut harness, "Run", "first partial one, ");
    assert!(harness.query_by_label("Restart").is_some());
    assert!(harness.query_by_label("Scanning 1 of 2").is_some());
    harness.get_by_label_contains("Bytes").click();
    settle(&mut harness);
    let sorting = |harness: &Harness<'_, App>| {
        results_shown(harness).map(|results| {
            results
                .columns
                .iter()
                .map(|column| (column.sorted, column.descending))
                .collect::<Vec<_>>()
        })
    };
    let sorted = sorting(&harness);

    // Esc hides, and the job goes on.
    harness.key_press(egui::Key::Escape);
    settle(&mut harness);
    assert_eq!(harness.state().display_modal, None);
    assert_eq!(jobs_running(&harness), 1, "still running");
    assert!(
        harness
            .query_by_label_contains("first partial one, ")
            .is_none()
    );

    // The status bar brings it back as it was.
    click_job(&mut harness);
    assert_eq!(
        harness.state().display_modal,
        Some(ModalWindow::PluginResults)
    );
    assert!(
        harness
            .query_by_label_contains("first partial one, ")
            .is_some()
    );
    assert_eq!(sorting(&harness), sorted);

    // Hide with the button; it ends while hidden and doesn't pop up.
    harness.get_by_label("Run in background").click();
    settle(&mut harness);
    assert_eq!(harness.state().display_modal, None);
    std::fs::write(one.join("finish"), "").expect("writes");
    jobs_end(&mut harness);
    assert_eq!(harness.state().display_modal, None, "no pop-up");

    click_status_item(&mut harness, "Slow: results");
    assert!(
        harness
            .query_by_label_contains("first done one, ")
            .is_some()
    );
    assert!(harness.query_by_label_contains("Updated").is_some());
    assert!(harness.query_by_label("Run").is_some());

    // Opening a row hides the dialog, and the way back stays.
    // (Clicks soon after the last one would count as a triple click.)
    for _ in 0..60 {
        harness.step();
    }
    harness.get_by_label_contains("first done one, ").click();
    harness.step();
    harness.get_by_label_contains("first done one, ").click();
    settle(&mut harness);
    wait(&mut harness, "the new tab", |harness| {
        tabs_at(harness, &one).len() >= 2
    });
    assert_eq!(harness.state().display_modal, None);
    assert!(harness.query_by_label("Slow: results").is_some());

    // The action brings it back too, and the status bar's × forgets it.
    open_slow(&mut harness);
    assert!(
        harness
            .query_by_label_contains("first done one, ")
            .is_some()
    );
    harness.key_press(egui::Key::Escape);
    settle(&mut harness);
    click_status_item(&mut harness, "Discard results");
    assert!(
        harness
            .state()
            .tabs
            .core_view()
            .plugin_kept_results
            .is_empty(),
        "the results are discarded"
    );
    assert!(harness.query_by_label("Slow: results").is_none());

    finish_plugins(harness);
    let _ = std::fs::remove_dir_all(&base);
}

/// Stop keeps what was found; Restart uses the current options, and the
/// status bar's × stops a run without losing its rows.
#[cfg(unix)]
#[test]
fn results_dialog_stops_and_restarts() {
    let _guard = egui_mev_test::snapshot_lock();
    let (mut harness, base, _one) = slow_harness("restart");

    open_slow(&mut harness);
    click_run(&mut harness, "Run", "first partial one, ");

    // Restart with the other option.
    harness.get_by_label("Second option").click();
    settle(&mut harness);
    click_run(&mut harness, "Restart", "second partial one, ");
    assert!(harness.query_by_label_contains("first partial").is_none());
    assert_eq!(jobs_running(&harness), 1);

    // Stop keeps the rows and says so.
    harness.get_by_label("Stop").click();
    jobs_end(&mut harness);
    assert!(
        harness
            .query_by_label_contains("second partial one, ")
            .is_some()
    );
    assert!(harness.query_by_label("Stopped early").is_some());
    assert!(harness.query_by_label("Run").is_some());
    assert_eq!(
        harness.state().display_modal,
        Some(ModalWindow::PluginResults)
    );

    // The status bar's × stops a running one, without losing the rows.
    click_run(&mut harness, "Run", "Scanning 1 of 2");
    harness.key_press(egui::Key::Escape);
    settle(&mut harness);
    click_status_item(&mut harness, "Cancel");
    jobs_end(&mut harness);
    assert_eq!(
        harness.state().tabs.core_view().plugin_kept_results.len(),
        1
    );
    assert!(harness.query_by_label("Slow: results").is_some());

    finish_plugins(harness);
    let _ = std::fs::remove_dir_all(&base);
}

/// Typing a size hides smaller rows at once, without a new scan, and the
/// filter stays for the next update.
#[cfg(unix)]
#[test]
fn results_dialog_filters_by_size() {
    let _guard = egui_mev_test::snapshot_lock();
    let (mut harness, base, one) = slow_harness("filter");
    open_slow(&mut harness);
    click_run(&mut harness, "Run", "first partial one, ");
    assert!(harness.query_by_label_contains("other, ").is_some());
    let job = harness.state().tabs.core_view().plugin_jobs[0].id;

    let type_amount = |harness: &mut Harness<'_, App>, text: &str| {
        let field =
            harness.get_by_role_and_label(egui::accesskit::Role::TextInput, "Hide smaller than");
        field.click();
        settle(harness);
        harness.key_press(egui::Key::Backspace);
        harness.step();
        let field =
            harness.get_by_role_and_label(egui::accesskit::Role::TextInput, "Hide smaller than");
        field.type_text(text);
        settle(harness);
    };
    type_amount(&mut harness, "1");
    assert!(
        harness
            .query_by_label_contains("first partial one, ")
            .is_some()
    );
    assert!(harness.query_by_label_contains("other, ").is_none());
    assert!(harness.query_by_label("Showing 1 of 2").is_some());
    assert_eq!(
        harness.state().tabs.core_view().plugin_jobs[0].id,
        job,
        "no new scan"
    );

    // The next update keeps it.
    std::fs::write(one.join("finish"), "").expect("writes");
    jobs_end(&mut harness);
    assert!(
        harness
            .query_by_label_contains("first done one, ")
            .is_some()
    );
    assert!(harness.query_by_label_contains("other, ").is_none());

    // Back to zero shows everything.
    type_amount(&mut harness, "0");
    assert!(harness.query_by_label_contains("other, ").is_some());

    finish_plugins(harness);
    let _ = std::fs::remove_dir_all(&base);
}

/// Runs the real Folder Usage on `dir`, leaving its results on screen.
#[cfg(unix)]
fn usage_results(state: &Path, dir: &Path, option: &str, row: &str) -> Harness<'static, App> {
    let mut harness = plugins_app(state, dir, &[]);
    run_action(&mut harness, "io.github.leinnan.folder-usage.scan");
    wait(&mut harness, "the options", |harness| {
        harness.query_by_label(option).is_some()
    });
    settle(&mut harness);
    harness.get_by_label(option).click();
    settle(&mut harness);
    harness.get_by_label("Run").click();
    wait(&mut harness, "the results", |harness| {
        jobs_running(harness) == 0 && harness.query_by_label_contains(row).is_some()
    });
    settle(&mut harness);
    harness
}

/// Right-clicks a row and chooses a menu entry.
#[cfg(unix)]
fn row_menu(harness: &mut Harness<'_, App>, row: &str, entry: &str) {
    harness.get_by_label_contains(row).click_secondary();
    settle(harness);
    harness.get_by_label(entry).click();
    settle(harness);
}

#[cfg(unix)]
fn row_text(harness: &Harness<'_, App>, row: &str) -> String {
    // Its label: kittest shows it only through the node's description.
    let node = format!("{:?}", harness.get_by_label_contains(row));
    node.split("label: \"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .unwrap_or_default()
        .to_owned()
}

/// Waits for a row's text to change, once a removal or a new measure is done.
#[cfg(unix)]
fn row_changes(harness: &mut Harness<'_, App>, row: &str, before: &str) {
    wait(harness, "the row to change", |harness| {
        harness.query_by_label_contains(row).is_some() && row_text(harness, row) != before
    });
}

#[cfg(unix)]
fn back_at_results(harness: &mut Harness<'_, App>) {
    wait(harness, "the results to come back", |harness| {
        harness.state().display_modal == Some(ModalWindow::PluginResults)
    });
    settle(harness);
}

#[cfg(unix)]
fn fixture_project(dir: &Path, name: &str, build: bool) {
    std::fs::create_dir_all(dir.join("src")).expect("creates");
    std::fs::write(
        dir.join("Cargo.toml"),
        format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"),
    )
    .expect("writes");
    std::fs::write(dir.join("src/main.rs"), "fn main() {}\n").expect("writes");
    if build {
        cargo_build(dir);
    }
}

#[cfg(unix)]
fn cargo_build(dir: &Path) {
    let cargo = directories::BaseDirs::new()
        .map(|dirs| dirs.home_dir().join(".cargo/bin/cargo"))
        .filter(|path| path.is_file())
        .map_or_else(|| "cargo".into(), PathBuf::from);
    let status = std::process::Command::new(cargo)
        .args(["build", "--offline", "--quiet"])
        .current_dir(dir)
        .status()
        .expect("cargo runs");
    assert!(status.success());
}

#[cfg(unix)]
fn fixture_base(name: &str) -> PathBuf {
    let base = std::env::temp_dir()
        .canonicalize()
        .expect("temp dir")
        .join(format!("dirfleet_plugins_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).expect("creates");
    base
}

/// Waits for the confirmation a row's entry asks for.
#[cfg(unix)]
fn confirmation(harness: &mut Harness<'_, App>) {
    wait(harness, "the confirmation", |harness| {
        harness.query_by_label_contains("Delete ").is_some()
    });
    settle(harness);
}

/// The row menu through the real app, on real Cargo projects: each entry asks
/// first, says what goes, comes back to the results and updates the row.
#[cfg(unix)]
#[test]
#[allow(clippy::too_many_lines)]
fn row_menu_asks_then_removes_and_updates_the_row() {
    let _guard = egui_mev_test::snapshot_lock();
    let base = fixture_base("row_menu");
    let state = state_beside(&base);
    let project = base.join("games/menu_project");
    fixture_project(&project, "menu_project", true);
    let neighbour = base.join("games/menu_neighbour");
    fixture_project(&neighbour, "menu_neighbour", false);
    let incremental = project.join("target/debug/incremental");
    let row = "games/menu_project, ";
    let mut harness = usage_results(&state, &base, "Rust projects anywhere below", row);

    // Asking, then Cancel: back at the results, nothing gone.
    row_menu(&mut harness, row, "Clear incremental…");
    confirmation(&mut harness);
    assert_eq!(harness.state().display_modal, Some(ModalWindow::PluginForm));
    assert!(
        harness
            .query_by_label_contains(&incremental.display().to_string())
            .is_some(),
        "says which folder goes"
    );
    harness.get_by_label("Cancel").click();
    back_at_results(&mut harness);
    assert!(incremental.is_dir());
    assert!(harness.query_by_label_contains(row).is_some());

    // Esc in the confirmation does the same.
    row_menu(&mut harness, row, "Clear incremental…");
    confirmation(&mut harness);
    harness.key_press(egui::Key::Escape);
    back_at_results(&mut harness);
    assert!(incremental.is_dir());

    // Confirming removes only the cache, and the row follows by itself.
    let before = row_text(&harness, row);
    row_menu(&mut harness, row, "Clear incremental…");
    confirmation(&mut harness);
    harness.get_by_label_contains("Delete ").click();
    wait(&mut harness, "the cache to go", |_| !incremental.exists());
    back_at_results(&mut harness);
    row_changes(&mut harness, row, &before);
    assert!(
        project.join("target/debug/build").is_dir(),
        "the rest of the build stays"
    );
    assert!(project.join("src/main.rs").is_file());
    cargo_build(&project);

    // Measure again sees what changed outside the app.
    wait(&mut harness, "the row to settle", |harness| {
        !row_text(harness, row).contains('…')
    });
    let before = row_text(&harness, row);
    std::fs::write(project.join("big.bin"), vec![1u8; 8 << 20]).expect("writes");
    for _ in 0..60 {
        harness.step();
    }
    row_menu(&mut harness, row, "Measure again");
    row_changes(&mut harness, row, &before);
    assert_eq!(
        harness.state().display_modal,
        Some(ModalWindow::PluginResults)
    );

    // Clear target, through cargo clean.
    wait(&mut harness, "the row to settle", |harness| {
        !row_text(harness, row).contains('…')
    });
    let before = row_text(&harness, row);
    row_menu(&mut harness, row, "Clear target…");
    confirmation(&mut harness);
    assert!(
        harness
            .query_by_label_contains(&project.join("target").display().to_string())
            .is_some()
    );
    harness.get_by_label_contains("Delete ").click();
    let gone = project.join("target");
    wait(&mut harness, "target to go", |_| !gone.exists());
    back_at_results(&mut harness);
    row_changes(&mut harness, row, &before);
    assert!(project.join("src/main.rs").is_file());

    // Remove folder: says what goes, Trash chosen unless changed, then gone.
    wait(&mut harness, "the row to settle", |harness| {
        !row_text(harness, row).contains('…')
    });
    row_menu(&mut harness, row, "Remove folder…");
    wait(&mut harness, "the confirmation", |harness| {
        harness.query_all_by_label("Move to Trash").next().is_some()
    });
    settle(&mut harness);
    assert!(
        harness
            .query_by_label_contains(&project.display().to_string())
            .is_some()
    );
    harness.get_by_label("Delete permanently").click();
    settle(&mut harness);
    // The radio reads "Delete …" too; the button comes after it.
    harness
        .query_all_by_label_contains("Delete ")
        .last()
        .expect("the button")
        .click();
    wait(&mut harness, "the folder to go", |_| !project.exists());
    back_at_results(&mut harness);
    wait(&mut harness, "the row to go", |harness| {
        harness.query_by_label_contains(row).is_none()
    });
    settle(&mut harness);
    assert!(
        neighbour.join("src/main.rs").is_file(),
        "its neighbour stays"
    );
    assert!(
        harness.query_by_label_contains("Projects: 1 · ").is_some(),
        "the totals follow"
    );

    finish_plugins(harness);
    let _ = std::fs::remove_dir_all(&base);
    let _ = std::fs::remove_dir_all(&state);
}

/// The safety checks of Rust Clean hold when reached from a row.
#[cfg(unix)]
#[test]
fn row_menu_keeps_the_rust_clean_checks() {
    let _guard = egui_mev_test::snapshot_lock();
    let base = fixture_base("row_checks");
    let state = state_beside(&base);
    std::fs::write(
        base.join("Cargo.toml"),
        "[workspace]\nmembers = [\"member\"]\nresolver = \"2\"\n",
    )
    .expect("writes");
    fixture_project(&base.join("member"), "member", false);
    cargo_build(&base);
    // Cargo can't read this one, and its `target` isn't provably Cargo's.
    let broken = base.join("broken");
    std::fs::create_dir_all(broken.join("target")).expect("creates");
    std::fs::write(broken.join("Cargo.toml"), "not toml [").expect("writes");
    std::fs::write(broken.join("target/precious.txt"), "keep").expect("writes");

    let member_row = "member, ";
    let mut harness = usage_results(&state, &base, "Subfolders of this folder", member_row);

    // A member clears the workspace's folder, and is told so.
    row_menu(&mut harness, member_row, "Clear target…");
    confirmation(&mut harness);
    assert!(
        harness
            .query_by_label_contains(&base.join("target").display().to_string())
            .is_some(),
        "names the workspace's target"
    );
    assert!(
        harness
            .query_by_label_contains("part of the workspace")
            .is_some()
    );
    harness.get_by_label("Cancel").click();
    back_at_results(&mut harness);
    assert!(base.join("target").is_dir());

    // A folder that isn't provably Cargo's is refused.
    row_menu(&mut harness, "broken, ", "Clear target…");
    wait(&mut harness, "the refusal", |harness| {
        harness
            .query_by_label_contains("doesn't look like")
            .is_some()
    });
    settle(&mut harness);
    assert!(
        harness.query_by_label_contains("Delete ").is_none(),
        "no way to go ahead"
    );
    assert_eq!(jobs_running(&harness), 0, "nothing started");
    assert!(broken.join("target/precious.txt").is_file());
    harness.get_by_label("Close").click();
    back_at_results(&mut harness);

    finish_plugins(harness);
    let _ = std::fs::remove_dir_all(&base);
    let _ = std::fs::remove_dir_all(&state);
}

/// While a scan runs its rows can't be acted on; opening and copying them
/// still work.
#[cfg(unix)]
#[test]
fn row_menu_waits_for_the_scan() {
    let _guard = egui_mev_test::snapshot_lock();
    let (mut harness, base, one) = slow_harness("row_wait");
    open_slow(&mut harness);
    let row = "first partial one, ";
    click_run(&mut harness, "Run", row);

    row_menu(&mut harness, row, "Do it…");
    assert_eq!(
        harness.state().display_modal,
        Some(ModalWindow::PluginResults),
        "disabled during the scan"
    );
    assert!(harness.state().tabs.core_view().plugin_form.is_none());
    // Esc closes the menu, and only the next one hides the dialog.
    harness.get_by_label_contains(row).click_secondary();
    settle(&mut harness);
    assert!(
        harness.query_by_label("Copy path").is_some(),
        "menu is open"
    );
    harness.key_press(egui::Key::Escape);
    settle(&mut harness);
    assert!(harness.query_by_label("Copy path").is_none(), "menu closed");
    assert_eq!(
        harness.state().display_modal,
        Some(ModalWindow::PluginResults),
        "the dialog stays"
    );
    harness.key_press(egui::Key::Escape);
    settle(&mut harness);
    assert_eq!(harness.state().display_modal, None);
    click_job(&mut harness);

    harness.get_by_label("Stop").click();
    jobs_end(&mut harness);
    row_menu(&mut harness, row, "Do it…");
    wait(&mut harness, "the form", |harness| {
        harness.query_by_label("Sure about it").is_some()
    });
    assert_eq!(harness.state().display_modal, Some(ModalWindow::PluginForm));
    settle(&mut harness);
    harness.get_by_label("Cancel").click();
    back_at_results(&mut harness);

    // Copy path and Open in new tab, which need no confirmation.
    row_menu(&mut harness, row, "Copy path");
    assert_eq!(
        harness.state().tabs.copied,
        [one.display().to_string()],
        "the row's path is on the clipboard"
    );
    row_menu(&mut harness, row, "Open in new tab");
    wait(&mut harness, "the new tab", |harness| {
        tabs_at(harness, &one).len() >= 2
    });
    assert_eq!(harness.state().display_modal, None);

    finish_plugins(harness);
    let _ = std::fs::remove_dir_all(&base);
}

/// Starts the slow plugin's confirm action from a row, through its form.
#[cfg(unix)]
fn confirm_row(harness: &mut Harness<'_, App>, row: &str) {
    row_menu(harness, row, "Do it…");
    wait(harness, "the form", |harness| {
        harness.query_by_label("Sure about it").is_some()
    });
    settle(harness);
    harness.get_by_label("Run").click();
    back_at_results(harness);
}

/// A row's cells as the core has them, by its folder.
#[cfg(unix)]
fn row_cells(harness: &Harness<'_, App>, path: &Path) -> Vec<String> {
    let path = path.display().to_string();
    results_shown(harness)
        .and_then(|results| results.rows.iter().find(|row| row.path == path))
        .map(|row| row.cells.clone())
        .unwrap_or_default()
}

/// What the results show from the moment a row's action is confirmed until
/// its new sizes are in.
#[cfg(unix)]
#[test]
fn rows_show_what_is_happening_to_them() {
    let _guard = egui_mev_test::snapshot_lock();
    let (mut harness, base, one) = slow_harness("row_status");
    let sub = one.join("sub");
    std::fs::create_dir_all(&sub).expect("creates");
    std::fs::write(one.join("finish"), "").expect("writes");
    open_slow(&mut harness);
    harness.get_by_label("Run").click();
    wait(&mut harness, "the results", |harness| {
        jobs_running(harness) == 0
            && harness
                .query_by_label_contains("first done one, ")
                .is_some()
    });
    settle(&mut harness);
    let row = "first done one, ";
    let other = "other, ";

    // Running shows at once, and only on that row; its sizes stay meanwhile.
    confirm_row(&mut harness, row);
    wait(&mut harness, "the row to say so", |harness| {
        row_text(harness, row).contains("Doing it…")
    });
    assert_eq!(
        row_cells(&harness, &one)[1],
        "2.00 GB",
        "sizes stay for now"
    );
    assert!(!row_text(&harness, other).contains('…'));

    // A second one waits its turn, as the plugin runs one at a time.
    confirm_row(&mut harness, other);
    wait(&mut harness, "the row to wait", |harness| {
        row_text(harness, other).contains("Waiting…")
    });

    // Neither can be started again meanwhile.
    for _ in 0..60 {
        harness.step();
    }
    row_menu(&mut harness, row, "Do it…");
    assert!(
        harness.state().tabs.core_view().plugin_form.is_none(),
        "disabled"
    );
    assert_eq!(
        harness.state().display_modal,
        Some(ModalWindow::PluginResults)
    );

    // Done: on to measuring, and the next one's turn.
    std::fs::write(one.join("release"), "").expect("writes");
    wait(&mut harness, "the second row's turn", |harness| {
        row_text(harness, other).contains("Doing it…")
    });

    // Failing says so on the row, and keeps its sizes.
    std::fs::write(sub.join("fail"), "").expect("writes");
    std::fs::write(sub.join("release"), "").expect("writes");
    wait(&mut harness, "the failure", |harness| {
        row_text(harness, other).contains("Failed")
    });
    assert_eq!(row_cells(&harness, &sub)[1], "1.00 MB");

    // The first row gets its new sizes and loses its status.
    wait(&mut harness, "new sizes", |harness| {
        let text = row_text(harness, row);
        text.contains("3.00 KB") && !text.contains('…')
    });
    jobs_end(&mut harness);

    // A failed row can be tried again.
    std::fs::remove_file(sub.join("fail")).expect("removes");
    for _ in 0..60 {
        harness.step();
    }
    confirm_row(&mut harness, other);
    wait(&mut harness, "new sizes", |harness| {
        row_text(harness, other).contains("3.00 KB")
    });
    jobs_end(&mut harness);

    finish_plugins(harness);
    let _ = std::fs::remove_dir_all(&base);
}

#[cfg(unix)]
const STATUS_MANIFEST: &str = r#"
api_version = 1
id = "test.status"
name = "Status"
version = "1.0.0"
author = "Test"

[activation]
always = true

[bar]
refresh_secs = 60

[inspector]
title = "Status"
targets = { kind = "files", max = 1 }

[events]
subscribe = ["folder_opened"]
"#;

#[cfg(unix)]
const STATUS_CODE: &str = r#"
local M = {}
function M.bar(ctx)
  return { { text = "bar for " .. dirfleet.path.name(ctx.dir) } }
end
function M.inspector(ctx)
  return { { "Picked", "section for " .. dirfleet.path.name(ctx.targets[1].path) } }
end
function M.on_folder_opened(ctx, data)
  dirfleet.notify("heard " .. dirfleet.path.name(ctx.dir))
end
return M
"#;

/// A plugin's bar under the files, its section in the inspector and what
/// it says on hearing a folder open, all from the core.
#[cfg(unix)]
#[test]
fn plugins_draw_their_bar_and_inspector_sections_and_hear_events() {
    let _guard = egui_mev_test::snapshot_lock();
    let base = fixture_base("status");
    let state = state_beside(&base);
    let sub = base.join("sub");
    std::fs::create_dir_all(&sub).expect("creates");
    std::fs::write(sub.join("a.txt"), "a").expect("writes");
    let mut harness = plugins_app(
        &state,
        &base,
        &[("test.status", STATUS_MANIFEST, STATUS_CODE)],
    );
    let base_name = base
        .file_name()
        .expect("a name")
        .to_string_lossy()
        .into_owned();
    wait(&mut harness, "the bar", |harness| {
        harness
            .query_by_label(&format!("bar for {base_name}"))
            .is_some()
    });

    // A folder opens: the plugin hears it, and its bar follows.
    let tab = harness.state().tabs.get_tab_ids()[0].number();
    harness
        .state_mut()
        .tabs
        .send_to_core(dirfleet_core::app::Event::Navigate {
            tab,
            path: sub.to_string_lossy().into_owned(),
        });
    wait(&mut harness, "the plugin to hear it", |harness| {
        harness.query_by_label_contains("heard sub").is_some()
    });
    wait(&mut harness, "the bar to follow", |harness| {
        harness.query_by_label("bar for sub").is_some()
    });

    // The inspector shows its section for the selected file.
    harness
        .state_mut()
        .tabs
        .send_to_core(dirfleet_core::app::Event::SetInspector { shown: true });
    wait(&mut harness, "the file listed", |harness| {
        harness
            .state()
            .tabs
            .tabs()
            .any(|tab| tab.rows.order.len() == 1)
    });
    if let Some(id) = harness.state_mut().tabs.get_current_index() {
        harness.state_mut().tabs.select_rows(id, [0]);
    }
    wait(&mut harness, "the section", |harness| {
        harness.query_by_label("section for a.txt").is_some()
    });

    finish_plugins(harness);
    let _ = std::fs::remove_dir_all(&base);
    let _ = std::fs::remove_dir_all(&state);
}

/// A plugin written into the plugins folder while the app runs is found.
#[cfg(unix)]
#[test]
fn a_plugin_added_while_the_app_runs_is_found() {
    let _guard = egui_mev_test::snapshot_lock();
    let base = fixture_base("reload");
    let state = state_beside(&base);
    let mut harness = plugins_app(&state, &base, &[]);
    let folder = state.join("plugins/test.status");
    std::fs::create_dir_all(&folder).expect("creates");
    std::fs::write(folder.join("plugin.toml"), STATUS_MANIFEST).expect("writes");
    let found = |harness: &Harness<'_, App>| {
        harness
            .state()
            .tabs
            .core_view()
            .plugins
            .plugins
            .iter()
            .any(|plugin| plugin.id == "test.status")
    };
    // The watch may start a few seconds late, and only sees saves made
    // after it: save again until it has.
    for save in 0..30 {
        std::fs::write(
            folder.join("main.lua"),
            format!("{STATUS_CODE}\n-- {save}\n"),
        )
        .expect("writes");
        for _ in 0..100 {
            harness.step();
            std::thread::sleep(std::time::Duration::from_millis(10));
            if found(&harness) {
                break;
            }
        }
        if found(&harness) {
            break;
        }
    }
    assert!(found(&harness), "the new plugin is found");
    finish_plugins(harness);
    let _ = std::fs::remove_dir_all(&base);
    let _ = std::fs::remove_dir_all(&state);
}

/// The bundled plugins through the real app: the results dialog, the job,
/// the file operation worker and opening a row. Only touches a temp folder.
#[cfg(unix)]
#[test]
#[allow(clippy::too_many_lines)]
fn folder_usage_and_rust_clean_through_the_app() {
    let _guard = egui_mev_test::snapshot_lock();
    let base = fixture_base("e2e");
    let state = state_beside(&base);
    let project = base.join("games/e2e_project");
    fixture_project(&project, "e2e_project", true);
    let incremental = project.join("target/debug/incremental");
    assert!(incremental.is_dir());

    // Folder Usage on the parent folder: the project is one level down. The
    // bug this guards against: with no other dialog open, the results must
    // be on screen as soon as the job has sent them, and stay there.
    let row = "games/e2e_project, ";
    let mut harness = usage_results(&state, &base, "Rust projects anywhere below", row);
    for _ in 0..8 {
        harness.step();
    }
    assert!(harness.query_by_label_contains(row).is_some());
    harness.get_by_label("Last change").click();
    harness.step();
    harness.get_by_label("target").click();
    harness.step();
    // Clicks soon after the headers' would count as a triple click.
    for _ in 0..60 {
        harness.step();
    }
    harness.get_by_label_contains(row).click();
    harness.step();
    harness.get_by_label_contains(row).click();
    wait(&mut harness, "the project to open", |harness| {
        !tabs_at(harness, &project).is_empty()
    });
    settle(&mut harness);
    assert_eq!(
        harness.state().display_modal,
        None,
        "opening a row hides the dialog"
    );
    let tab = tabs_at(&harness, &project)[0];

    // Clear incremental: only the cache goes, and the project still builds.
    run_action_in(
        &mut harness,
        tab,
        "io.github.leinnan.rust-clean.clear_incremental",
    );
    confirmation(&mut harness);
    harness.get_by_label_contains("Delete ").click();
    wait(&mut harness, "the cache to go", |_| !incremental.exists());
    assert!(
        project.join("target/debug/build").is_dir(),
        "the rest of the build stays"
    );
    assert!(project.join("src/main.rs").is_file());
    cargo_build(&project);
    assert!(incremental.is_dir());

    // Clear target: cargo clean through the job.
    jobs_end(&mut harness);
    run_action_in(
        &mut harness,
        tab,
        "io.github.leinnan.rust-clean.clear_target",
    );
    confirmation(&mut harness);
    harness.get_by_label_contains("Delete ").click();
    let target = project.join("target");
    wait(&mut harness, "target to go", |_| !target.exists());
    assert!(project.join("src/main.rs").is_file());
    assert!(project.join("Cargo.toml").is_file());

    finish_plugins(harness);
    let _ = std::fs::remove_dir_all(&base);
    let _ = std::fs::remove_dir_all(&state);
}

/// A list of `paths` with the given rows selected; names without an extension are folders.
fn entry_menu_harness(
    paths: &[&str],
    selected: &[usize],
    size: egui::Vec2,
) -> Harness<'static, App> {
    let mut app = fixture(Appearance::Dark, false, false);
    let entries: Vec<DirEntry> = paths
        .iter()
        .map(|path| {
            let mut entry = DirEntry::test_new(path);
            if Path::new(path).extension().is_none() {
                entry.meta.entry_type = crate::data::files::EntryType::Directory;
            }
            entry
        })
        .collect();
    show_entries(&mut app, &entries);
    let mut harness = Harness::builder()
        .with_options(egui_mev_test::snapshot_options())
        .with_size(size)
        .build_ui_state(draw, app);
    harness.run_steps(4);
    let id = harness.state_mut().tabs.get_current_index().expect("tab");
    harness
        .state_mut()
        .tabs
        .select_rows(id, selected.iter().copied());
    harness.run_steps(2);
    harness
}

fn has_label(harness: &Harness<'_, App>, label: &str) -> bool {
    harness.query_all_by_label_contains(label).next().is_some()
}

#[test]
fn entry_menu_keeps_rare_actions_in_submenus() {
    let _guard = egui_mev_test::snapshot_lock();
    let mut harness = entry_menu_harness(
        &[
            "/virtual/menu/sample clip.mp4",
            "/virtual/menu/sample folder",
        ],
        &[0],
        egui::vec2(1100.0, 720.0),
    );

    harness
        .get_by_label_contains("sample clip")
        .click_secondary();
    harness.run_steps(4);
    for label in ["Cut", "Rename", "Select thumbnail…", "More"] {
        assert!(has_label(&harness, label), "{label} is at the top level");
    }
    for label in [
        "Move to",
        "Copy to",
        "Duplicate",
        "Copy as path",
        "Delete permanently",
    ] {
        assert!(!has_label(&harness, label), "{label} is in a submenu");
    }
    harness.get_by_label("More").click();
    harness.run_steps(4);
    for label in [
        "Move to",
        "Copy to",
        "Duplicate",
        "Copy as path",
        "Delete permanently",
    ] {
        assert!(has_label(&harness, label), "{label} is under More");
    }
    assert!(!has_label(&harness, "Choose folder…"));
    harness.get_by_label("Move to").click();
    harness.run_steps(4);
    assert!(has_label(&harness, "Choose folder…"), "nested under More");
    harness.key_press(egui::Key::Escape);
    harness.run_steps(4);

    harness
        .get_by_label_contains("sample folder")
        .click_secondary();
    harness.run_steps(4);
    assert!(has_label(&harness, "Paste into folder"));
    assert!(has_label(&harness, "Add to favorites"));
    assert!(!has_label(&harness, "Thumbnail"), "only for videos");
    assert!(!has_label(&harness, "New window"), "under Open in");
    harness.get_by_label("Open in").click();
    harness.run_steps(4);
    for label in ["New tab", "New window", "Terminal"] {
        assert!(has_label(&harness, label), "{label} is under Open in");
    }
}

#[test]
fn entry_menu_uses_a_thumbnail_submenu_only_for_two_options() {
    let _guard = egui_mev_test::snapshot_lock();
    let clip = "/virtual/menu/chosen clip.mp4";
    let menu_harness = || {
        let mut harness = entry_menu_harness(&[clip], &[0], egui::vec2(1100.0, 720.0));
        harness
            .get_by_label_contains("chosen clip")
            .click_secondary();
        harness.run_steps(4);
        harness
    };

    crate::app::thumbnail_choice::clear(Path::new(clip));
    let harness = menu_harness();
    assert!(has_label(&harness, "Select thumbnail…"), "shown directly");
    assert!(
        !has_label(&harness, "Thumbnail"),
        "no submenu for one option"
    );
    assert!(!has_label(&harness, "Reset thumbnail"));
    drop(harness);

    crate::app::thumbnail_choice::set(Path::new(clip), 0, 0, std::time::Duration::from_secs(1));
    let mut harness = menu_harness();
    assert!(!has_label(&harness, "Select thumbnail…"), "in the submenu");
    assert!(!has_label(&harness, "Reset thumbnail"), "in the submenu");
    harness.get_by_label("Thumbnail").click();
    harness.run_steps(4);
    assert!(has_label(&harness, "Select thumbnail…"));
    assert!(has_label(&harness, "Reset thumbnail"));

    crate::app::thumbnail_choice::clear(Path::new(clip));
}

#[test]
fn entry_menu_scrolls_inside_a_short_window() {
    let _guard = egui_mev_test::snapshot_lock();
    let height = 150.0;
    let mut harness = entry_menu_harness(
        &["/virtual/menu/sample note.txt"],
        &[0],
        egui::vec2(800.0, height),
    );
    harness
        .get_by_label_contains("sample note")
        .click_secondary();
    harness.run_steps(6);

    let last = if cfg!(windows) {
        "Windows context menu"
    } else {
        "More"
    };
    let first = harness.get_by_label("Open").rect();
    assert!(
        first.top() >= 0.0,
        "the menu starts in the window: {first:?}"
    );
    // Other systems have fewer rows, which may just fit.
    let overflow = harness
        .get_by_role_and_label(egui::accesskit::Role::Button, last)
        .rect();
    assert!(
        !cfg!(windows) || overflow.bottom() > height,
        "too long to fit: {overflow:?}"
    );

    harness
        .get_by_role_and_label(egui::accesskit::Role::Button, last)
        .scroll_to_me();
    harness.run_steps(6);
    let scrolled = harness
        .get_by_role_and_label(egui::accesskit::Role::Button, last)
        .rect();
    assert!(scrolled.bottom() <= height, "reachable: {scrolled:?}");
}

/// The shell builds a menu for items of one folder only.
#[cfg(windows)]
#[test]
fn windows_context_menu_needs_one_parent_folder() {
    let _guard = egui_mev_test::snapshot_lock();
    let size = egui::vec2(1100.0, 720.0);
    let mut harness = entry_menu_harness(
        &["/virtual/menu/sample a.txt", "/virtual/menu/sample b.txt"],
        &[0, 1],
        size,
    );
    harness.get_by_label_contains("sample a").click_secondary();
    harness.run_steps(4);
    assert!(has_label(&harness, "Windows context menu"));

    let mut harness = entry_menu_harness(
        &["/virtual/one/sample a.txt", "/virtual/two/sample b.txt"],
        &[0, 1],
        size,
    );
    harness.get_by_label_contains("sample a").click_secondary();
    harness.run_steps(4);
    assert!(has_label(&harness, "Rename"), "the menu is open");
    assert!(!has_label(&harness, "Windows context menu"));
}

#[test]
fn the_list_draws_the_core_s_groups_under_headings_and_rows_stay_clickable() {
    let _guard = egui_mev_test::snapshot_lock();
    let folder = std::env::temp_dir().join(format!("dirfleet_groups_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(folder.join("sub")).expect("creates");
    for name in ["notes.txt", "photo.png"] {
        std::fs::write(folder.join(name), name).expect("writes");
    }
    let mut tabs = Workspace::from_tabs(vec![TabData::from_path(&folder)]);
    tabs.focused = true;
    let app = App {
        tabs,
        ..Default::default()
    };
    let mut harness = Harness::builder()
        .with_size(egui::vec2(900.0, 600.0))
        .build_ui_state(
            |root, app: &mut App| {
                let ctx = root.ctx().clone();
                ui::configure_test(&ctx, false);
                app.drain_command_queue(&ctx);
                app.render_browser(root);
                ctx.request_repaint();
            },
            app,
        );
    let listed = |harness: &mut Harness<'_, App>| {
        harness
            .state_mut()
            .tabs
            .get_current_tab()
            .is_some_and(|tab| tab.rows.order.len() == 3 && tab.view.group_by.is_some())
    };
    for _ in 0..3000 {
        if listed(&mut harness) {
            break;
        }
        harness.step();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(listed(&mut harness), "the core listed the folder");
    let id = harness.state_mut().tabs.get_current_index().expect("tab");
    // As the Group by menu does.
    ActionToPerform::CoreEvent(Box::new(dirfleet_core::app::Event::SetGroupBy {
        tab: id.number(),
        group: dirfleet_core::GroupBy::Kind,
    }))
    .schedule(&harness.ctx);
    let grouped = |harness: &mut Harness<'_, App>| {
        harness
            .state_mut()
            .tabs
            .get_current_tab()
            .is_some_and(|tab| tab.view.headings.len() == 3)
    };
    for _ in 0..3000 {
        if grouped(&mut harness) {
            break;
        }
        harness.step();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(grouped(&mut harness), "one heading for each kind");
    let labels: Vec<String> = harness.state().tabs.core_cells[&id]
        .groups
        .iter()
        .map(|group| group.label.clone())
        .collect();
    harness.run_steps(2);
    for label in &labels {
        assert!(
            harness.query_by_label(label).is_some(),
            "the {label} heading is drawn"
        );
    }
    // The last row sits below three headings; clicking it selects it.
    harness.get_by_label("photo.png").click();
    harness.run_steps(2);
    let tab = harness.state_mut().tabs.get_current_tab().expect("tab");
    let selected: Vec<&str> = tab
        .selection
        .rows()
        .filter_map(|row| tab.entry_at(row).map(|entry| entry.file_name))
        .collect();
    assert_eq!(selected, ["photo.png"]);

    // Clicking a heading selects its group, in the core and so in egui.
    let photos = labels
        .iter()
        .position(|label| label != &labels[0])
        .expect("another group");
    harness.get_by_label(&labels[photos]).click();
    for _ in 0..20 {
        harness.step();
    }
    let tab = harness.state_mut().tabs.get_current_tab().expect("tab");
    let first = tab.view.headings[photos];
    let rows: Vec<usize> = tab.selection.rows().collect();
    assert_eq!(rows, [first], "the group's one row");
    drop(harness);
    let _ = std::fs::remove_dir_all(&folder);
}

#[test]
fn the_grid_puts_each_group_on_lines_of_its_own_and_arrows_keep_the_column() {
    let _guard = egui_mev_test::snapshot_lock();
    let folder = std::env::temp_dir().join(format!("dirfleet_grid_groups_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).expect("creates");
    for name in ["a.txt", "b.txt", "c.txt", "d.png"] {
        std::fs::write(folder.join(name), name).expect("writes");
    }
    let mut tabs = Workspace::from_tabs(vec![TabData::from_path(&folder)]);
    tabs.focused = true;
    let app = App {
        tabs,
        ..Default::default()
    };
    let mut harness = Harness::builder()
        .with_size(egui::vec2(900.0, 700.0))
        .build_ui_state(
            move |root, app: &mut App| {
                let ctx = root.ctx().clone();
                ui::configure_test(&ctx, false);
                app.drain_command_queue(&ctx);
                app.render_browser(root);
                ctx.request_repaint();
            },
            app,
        );
    let ready = |harness: &mut Harness<'_, App>, what: &dyn Fn(&TabData) -> bool| {
        for _ in 0..3000 {
            let tab = harness.state_mut().tabs.get_current_tab().expect("tab");
            if what(tab) {
                return;
            }
            harness.step();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("never ready");
    };
    ready(&mut harness, &|tab| {
        tab.rows.order.len() == 4 && tab.view.group_by.is_some()
    });
    let id = harness.state_mut().tabs.get_current_index().expect("tab");
    // The folder shows as a grid, as the core keeps its view.
    let grid = dirfleet_core::app::FolderView {
        display: DisplayType::Icons,
        ..Default::default()
    };
    harness.state_mut().tabs.set_folder_view(id, grid);
    ActionToPerform::CoreEvent(Box::new(dirfleet_core::app::Event::SetGroupBy {
        tab: id.number(),
        group: dirfleet_core::GroupBy::Kind,
    }))
    .schedule(&harness.ctx);
    ready(&mut harness, &|tab| {
        tab.view
            .grid_layout
            .as_ref()
            .is_some_and(|layout| layout.lines.len() >= 2)
    });
    let labels: Vec<String> = harness.state().tabs.core_cells[&id]
        .groups
        .iter()
        .map(|group| group.label.clone())
        .collect();
    harness.run_steps(2);
    for label in &labels {
        assert!(
            harness.query_by_label(label).is_some(),
            "the {label} heading"
        );
    }

    // The cursor on the first group's first row; down goes to the next
    // group's line, past its heading, as near the column as it has.
    let layout = harness
        .state_mut()
        .tabs
        .get_current_tab()
        .and_then(|tab| tab.view.grid_layout.clone())
        .expect("a layout");
    let first = harness
        .state_mut()
        .tabs
        .get_current_tab()
        .expect("tab")
        .view
        .headings
        .first()
        .copied();
    let first = first.unwrap_or(0);
    harness.state_mut().tabs.select_rows(id, [first]);
    harness.run_steps(2);
    harness.key_press(egui::Key::ArrowDown);
    harness.run_steps(2);
    let tab = harness.state_mut().tabs.get_current_tab().expect("tab");
    assert_eq!(tab.selection.cursor(), Some(layout.step(first, 1)));
    drop(harness);
    let _ = std::fs::remove_dir_all(&folder);
}

/// A real folder holding `files` (name and contents), shown as icons in the
/// app, drawn with the asset manager's frame around it, as `App::ui` does.
fn media_harness(
    folder: &Path,
    files: &[(&str, Vec<u8>)],
) -> (Harness<'static, App>, crate::app::dock::TabId) {
    let _ = std::fs::remove_dir_all(folder);
    std::fs::create_dir_all(folder).expect("creates");
    for (name, bytes) in files {
        std::fs::write(folder.join(name), bytes).expect("writes");
    }
    let mut tabs = Workspace::from_tabs(vec![TabData::from_path(folder)]);
    let id = tabs.get_current_index().expect("a tab");
    tabs.focused = true;
    let app = App {
        tabs,
        ..Default::default()
    };
    let harness = Harness::builder()
        .with_size(egui::vec2(800.0, 600.0))
        .build_ui_state(
            |root, app: &mut App| {
                let ctx = root.ctx().clone();
                let fonts = egui::Id::unique("media_fixture_fonts");
                if !ctx.data(|data| data.get_temp::<bool>(fonts).unwrap_or(false)) {
                    ui::configure_test(&ctx, false);
                    ctx.data_mut(|data| data.insert_temp(fonts, true));
                }
                app.assets.begin_frame();
                app.assets.poll_results(&ctx);
                app.drain_command_queue(&ctx);
                app.render_browser(root);
                app.drain_command_queue(&ctx);
                app.assets.end_frame();
            },
            app,
        );
    // Shown as icons, as the toolbar does, once the core lists the folder.
    let mut harness = harness;
    step_until(&mut harness, "listed", |app| {
        app.tabs
            .shown_in_core(id)
            .filter(|tab| !tab.rows.is_empty())
            .map(|_| ())
    });
    let tabs = &mut harness.state_mut().tabs;
    let view = dirfleet_core::app::FolderView {
        display: DisplayType::Icons,
        ..tabs.get_tab_by_id(id).expect("tab").folder_view
    };
    assert!(tabs.set_folder_view(id, view), "shown as icons");
    (harness, id)
}

/// Steps `harness` until `done` finds something, for up to a minute.
fn step_until<T>(
    harness: &mut Harness<'static, App>,
    what: &str,
    mut done: impl FnMut(&App) -> Option<T>,
) -> T {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        harness.run_steps(1);
        if let Some(found) = done(harness.state()) {
            return found;
        }
        assert!(std::time::Instant::now() < deadline, "never {what}");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// The core's row named `name` in tab `id`.
fn core_row(
    app: &App,
    id: crate::app::dock::TabId,
    name: &str,
) -> Option<dirfleet_core::app::RowView> {
    app.tabs
        .shown_in_core(id)
        .and_then(|tab| tab.rows.iter().find(|row| row.name == name).cloned())
}

fn png_bytes() -> Vec<u8> {
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_pixel(64, 48, image::Rgb([200, 40, 40]))
        .write_to(&mut bytes, image::ImageFormat::Png)
        .expect("encodes a picture");
    bytes.into_inner()
}

fn gif_bytes() -> Vec<u8> {
    let mut bytes = Vec::new();
    {
        let mut encoder = image::codecs::gif::GifEncoder::new(&mut bytes);
        for shade in [40, 200] {
            let frame = image::RgbaImage::from_pixel(48, 48, image::Rgba([shade, 90, 160, 255]));
            encoder
                .encode_frame(image::Frame::from_parts(
                    frame,
                    0,
                    0,
                    image::Delay::from_numer_denom_ms(100, 1),
                ))
                .expect("encodes a frame");
        }
    }
    bytes
}

/// Thumbnails are made once, by the core's effects, and egui draws the file
/// they made: a picture in a real folder shows on its grid tile from the
/// core's thumbnail cache.
#[test]
fn the_grid_draws_the_thumbnail_the_core_made() {
    let _guard = egui_mev_test::snapshot_lock();
    let folder = std::env::temp_dir().join(format!("dirfleet_egui_media_{}", std::process::id()));
    let (mut harness, id) = media_harness(&folder, &[("photo.png", png_bytes())]);
    let file = step_until(&mut harness, "drawn", |app| {
        core_row(app, id, "photo.png")
            .map(|row| row.thumbnail)
            .filter(|file| !file.is_empty() && app.assets.holds_texture(file))
    });
    let file = Path::new(&file);
    assert!(file.is_file(), "a file in the thumbnail cache");
    assert!(
        !file.starts_with(&folder),
        "the core's file, not the picture"
    );
    let _ = std::fs::remove_dir_all(&folder);
}

/// egui tells the core which tile the pointer is on, and the core decides
/// when it has rested there: only then does it make the animation, which
/// egui plays.
#[test]
fn a_gif_tile_plays_once_the_core_says_the_pointer_rested_on_it() {
    let _guard = egui_mev_test::snapshot_lock();
    let folder = std::env::temp_dir().join(format!("dirfleet_egui_hover_{}", std::process::id()));
    let (mut harness, id) = media_harness(&folder, &[("clip.gif", gif_bytes())]);
    step_until(&mut harness, "given a still", |app| {
        core_row(app, id, "clip.gif").filter(|row| app.assets.holds_texture(&row.thumbnail))
    });
    harness.run_steps(5);
    assert_eq!(
        core_row(harness.state(), id, "clip.gif").map(|row| row.animation),
        Some(String::new()),
        "nothing plays before the pointer comes"
    );
    harness.get_by_label("clip.gif").hover();
    let animation = step_until(&mut harness, "played", |app| {
        core_row(app, id, "clip.gif")
            .map(|row| row.animation)
            .filter(|file| !file.is_empty() && app.assets.holds_animation(file))
    });
    assert_eq!(
        harness
            .state_mut()
            .tabs
            .get_tab_by_id(id)
            .and_then(|tab| tab.view.hovered_tile),
        Some(0)
    );
    assert!(Path::new(&animation).is_file(), "the core's animation file");
    let _ = std::fs::remove_dir_all(&folder);
}
