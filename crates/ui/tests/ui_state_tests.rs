use file_index_core::ipc::{ResultRow, SortColumn, SortOrder};
use desktop_search_ui::config::{parse_hex_rgba, AppConfig, LanguagePref, ThemePreset};
use desktop_search_ui::i18n::{resolve_locale_tag, EN, ES};
use desktop_search_ui::format_helpers::{
    file_type_badge, find_query_match_ranges, format_relative_time, short_parent_path,
};
use desktop_search_ui::state::{
    eval_floating_entrance, floating_target_height, AppState, FloatingEntranceStyle, FloatingPhase,
    RowActionFocus, UiAction, WindowMode, FLOATING_COMPACT_H, FLOATING_EXPANDED_H,
    FLOATING_MAX_ROWS, FLOATING_MIN_ROWS,
};
use tempfile::tempdir;

#[test]
fn floating_bar_focus_escape_clear_and_launch_transitions() {
    let mut st = AppState::new(WindowMode::Hidden);

    // Hotkey opens floating bar in Compact state without X
    assert_eq!(
        st.on_global_hotkey(),
        UiAction::ShowFloatingBar { focus: true }
    );
    assert_eq!(st.mode, WindowMode::FloatingBar);
    assert_eq!(st.floating_phase(), FloatingPhase::Compact);
    assert!(!st.show_clear_button());

    // Empty + focus lost -> hides to tray
    assert_eq!(st.on_focus_lost(), UiAction::HideWindow);
    assert_eq!(st.mode, WindowMode::Hidden);

    // Reopen and type text -> Expanded (min 1 row height when no results yet) + X visible
    st.on_global_hotkey();
    assert_eq!(st.on_text_changed("rust".into()), UiAction::QueryChanged);
    assert_eq!(st.floating_phase(), FloatingPhase::Expanded);
    assert!(st.show_clear_button());
    assert_eq!(st.anim_target, floating_target_height(FLOATING_MIN_ROWS));

    // Non-empty + focus lost -> stays visible (yielding focus/Z-order)
    assert_eq!(st.on_focus_lost(), UiAction::None);
    assert_eq!(st.mode, WindowMode::FloatingBar);
    assert!(!st.focused);

    // Hotkey while unfocused -> regains focus
    assert_eq!(st.on_global_hotkey(), UiAction::FocusFloatingBar);
    assert!(st.focused);

    // Context menu open protects against focus lost even if empty
    st.context_menu_open = true;
    assert_eq!(st.on_global_hotkey(), UiAction::None);
    st.context_menu_open = false;

    // Clear button X -> clears text and collapses to Compact without hiding
    assert_eq!(st.on_clear_button(), UiAction::QueryChanged);
    assert!(st.query.is_empty());
    assert_eq!(st.mode, WindowMode::FloatingBar);
    assert_eq!(st.anim_target, FLOATING_COMPACT_H);

    // Type again, then Escape -> hides and clears text
    st.on_text_changed("cargo".into());
    assert_eq!(st.on_escape(), UiAction::HideWindow);
    assert_eq!(st.mode, WindowMode::Hidden);
    assert!(st.query.is_empty());

    // Launch result: failed stays open with error; succeeded hides and clears
    st.on_global_hotkey();
    st.on_text_changed("doc".into());
    assert_eq!(
        st.on_launch_result(false, Some("Acceso denegado".into())),
        UiAction::None
    );
    assert_eq!(st.mode, WindowMode::FloatingBar);
    assert_eq!(st.status_error.as_deref(), Some("Acceso denegado"));

    assert_eq!(st.on_launch_result(true, None), UiAction::HideWindow);
    assert_eq!(st.mode, WindowMode::Hidden);
    assert!(st.query.is_empty());
}

#[test]
fn keyboard_navigation_clamps_bounds() {
    let mut st = AppState::new(WindowMode::MainWindow);
    st.rows = vec![
        ResultRow {
            drive: b'C',
            entry_idx: 1,
            name: "a.txt".into(),
            parent_path: r"C:\".into(),
            is_dir: false,
        },
        ResultRow {
            drive: b'C',
            entry_idx: 2,
            name: "b.txt".into(),
            parent_path: r"C:\Docs".into(),
            is_dir: false,
        },
    ];
    st.move_selection(-5);
    assert_eq!(st.selected_row, 0);
    st.move_selection(1);
    assert_eq!(st.selected_row, 1);
    assert_eq!(st.selected_full_path().as_deref(), Some(r"C:\Docs\b.txt"));
    st.move_selection(10);
    assert_eq!(st.selected_row, 1);
}

#[test]
fn config_roundtrip_and_corrupt_fallback() {
    let dir = tempdir().unwrap();
    let cfg_path = dir.path().join("config.toml");

    let mut cfg = AppConfig::default();
    cfg.apply_preset(ThemePreset::LightUnified);
    cfg.language = LanguagePref::Es;
    cfg.start_with_windows = false;
    cfg.save_to(&cfg_path).unwrap();

    let loaded = AppConfig::load_from(&cfg_path);
    assert_eq!(loaded, cfg);
    assert_eq!(loaded.theme_tokens.bg_window, "#FFFFFF");
    assert_eq!(loaded.theme_tokens.accent, "#2563EB");

    // Corrupt TOML falls back safely to industry-standard dark defaults (#18181B / #F4F4F5 / #3B82F6)
    std::fs::write(&cfg_path, "not valid toml = [[[").unwrap();
    let fallback = AppConfig::load_from(&cfg_path);
    assert_eq!(fallback, AppConfig::default());
    assert_eq!(fallback.theme_tokens.bg_window, "#18181B");
    assert_eq!(fallback.theme_tokens.text_primary, "#F4F4F5");
    assert_eq!(fallback.theme_tokens.accent, "#3B82F6");

    // Custom HSV color roundtrip and live token derivation
    use desktop_search_ui::config::{hex_to_hsv, hsv_to_hex, ColorTokenTarget};
    let (h, s, v) = hex_to_hsv("#3B82F6");
    assert_eq!(hsv_to_hex(h, s, v), "#3B82F6");
    let mut custom_cfg = AppConfig::default();
    custom_cfg.set_custom_color(ColorTokenTarget::Accent, "#10B981".into());
    assert_eq!(custom_cfg.theme_preset, ThemePreset::Custom);
    assert_eq!(custom_cfg.theme_tokens.accent, "#10B981");

    // Column sort toggle
    let mut st = AppState::new(WindowMode::MainWindow);
    assert_eq!(st.toggle_sort(SortColumn::Name), UiAction::QueryChanged);
    assert_eq!(st.sort_col, SortColumn::Name);
    assert_eq!(st.sort_order, SortOrder::Asc);
    st.toggle_sort(SortColumn::Name);
    assert_eq!(st.sort_order, SortOrder::Desc);

    let (r, g, b, a) = parse_hex_rgba("#18181B");
    assert!((r - 0x18 as f32 / 255.0).abs() < 0.01);
    assert!((g - 0x18 as f32 / 255.0).abs() < 0.01);
    assert!((b - 0x1B as f32 / 255.0).abs() < 0.01);
    assert_eq!(a, 1.0);
}

#[test]
fn i18n_bcp47_detection() {
    assert_eq!(resolve_locale_tag("es-MX").col_location, ES.col_location);
    assert_eq!(resolve_locale_tag("ES-es").col_location, ES.col_location);
    assert_eq!(resolve_locale_tag("es").col_location, ES.col_location);
    assert_eq!(resolve_locale_tag("en-US").col_location, EN.col_location);
    assert_eq!(resolve_locale_tag("fr-FR").col_location, EN.col_location);
}

#[test]
fn unified_shortcuts_table_and_text_editing() {
    use desktop_search_ui::shortcuts::{resolve_shortcut, KeyEvent, LogicalKey as K, ShortcutCommand as C};

    let primary = |key| KeyEvent { key, primary: true, word_mod: true, shift: false, alt: false };
    assert_eq!(resolve_shortcut(primary(K::Char('S'))), Some(C::SelectAll));
    assert_eq!(resolve_shortcut(primary(K::Char('A'))), Some(C::SelectAll));
    assert_eq!(resolve_shortcut(primary(K::Char('C'))), Some(C::Copy));
    assert_eq!(resolve_shortcut(primary(K::Char('X'))), Some(C::Cut));
    assert_eq!(resolve_shortcut(primary(K::Char('V'))), Some(C::Paste));
    assert_eq!(resolve_shortcut(primary(K::Char('F'))), Some(C::FocusAndSelectAll));
    assert_eq!(resolve_shortcut(primary(K::Char('L'))), Some(C::FocusAndSelectAll));
    assert_eq!(resolve_shortcut(primary(K::Char(','))), Some(C::ToggleSettings));
    assert_eq!(resolve_shortcut(primary(K::Enter)), Some(C::RevealInFolder));
    assert_eq!(resolve_shortcut(primary(K::Home)), Some(C::JumpToStart));
    assert_eq!(resolve_shortcut(primary(K::End)), Some(C::JumpToEnd));
    assert_eq!(
        resolve_shortcut(KeyEvent { key: K::Char('C'), primary: true, word_mod: true, shift: true, alt: false }),
        Some(C::CopySelectedPath)
    );
    assert_eq!(
        resolve_shortcut(KeyEvent { key: K::Char('A'), primary: true, word_mod: true, shift: true, alt: false }),
        Some(C::SelectAllRows)
    );
    assert_eq!(
        resolve_shortcut(KeyEvent { key: K::Up, primary: false, word_mod: false, shift: true, alt: false }),
        Some(C::ExtendSelection(-1))
    );
    assert_eq!(
        resolve_shortcut(KeyEvent { key: K::Down, primary: false, word_mod: false, shift: true, alt: false }),
        Some(C::ExtendSelection(1))
    );
    assert_eq!(
        resolve_shortcut(KeyEvent { key: K::Down, primary: false, word_mod: false, shift: false, alt: true }),
        Some(C::OpenHistory)
    );
    assert_eq!(
        resolve_shortcut(KeyEvent { key: K::Right, primary: false, word_mod: false, shift: false, alt: true }),
        None
    );
    assert_eq!(
        resolve_shortcut(KeyEvent { key: K::Left, primary: false, word_mod: false, shift: false, alt: true }),
        None
    );
    assert_eq!(
        resolve_shortcut(KeyEvent { key: K::Backspace, primary: false, word_mod: true, shift: false, alt: false }),
        Some(C::DeleteWordBack)
    );
    assert_eq!(
        resolve_shortcut(KeyEvent { key: K::F10, primary: false, word_mod: false, shift: true, alt: false }),
        Some(C::OpenContextMenu)
    );
    assert_eq!(
        resolve_shortcut(KeyEvent { key: K::F5, primary: false, word_mod: false, shift: false, alt: false }),
        Some(C::RescanIndex)
    );
    assert_eq!(
        resolve_shortcut(KeyEvent { key: K::F11, primary: false, word_mod: false, shift: false, alt: false }),
        Some(C::ToggleMaximize)
    );

    // UTF-8 safe selection, replacement, cursor movement, and word delete
    let mut st = AppState::new(WindowMode::MainWindow);
    st.insert_text("hola niño.pdf");
    assert_eq!(st.query, "hola niño.pdf");
    st.select_all();
    assert_eq!(st.selected_text(), Some("hola niño.pdf"));
    st.insert_text("nuevo archivo");
    assert_eq!(st.query, "nuevo archivo");
    assert_eq!(st.selected_text(), None);

    st.delete_word_back();
    assert_eq!(st.query, "nuevo ");
    st.move_cursor_home(false);
    st.move_cursor_right(true);
    st.move_cursor_right(true);
    assert_eq!(st.selected_text(), Some("nu"));
    let (cut, _) = st.cut_selected_text();
    assert_eq!(cut.as_deref(), Some("nu"));
    assert_eq!(st.query, "evo ");
}

#[test]
fn floating_bar_dynamic_height_and_format_helpers() {
    // Variable height clamped between 1 and 9 rows
    assert_eq!(floating_target_height(0), floating_target_height(FLOATING_MIN_ROWS));
    assert!(floating_target_height(4) > floating_target_height(1));
    assert!(floating_target_height(4) < floating_target_height(FLOATING_MAX_ROWS));
    assert_eq!(floating_target_height(FLOATING_MAX_ROWS), FLOATING_EXPANDED_H);
    assert_eq!(floating_target_height(25), FLOATING_EXPANDED_H);

    // sync_floating_height tracks rows.len()
    let mut st = AppState::new(WindowMode::FloatingBar);
    st.on_text_changed("pdf".into());
    st.rows = (0..4)
        .map(|i| ResultRow {
            drive: b'C',
            entry_idx: i,
            name: format!("doc_{i}.pdf"),
            parent_path: r"C:\Docs".into(),
            is_dir: false,
        })
        .collect();
    assert!(st.sync_floating_height());
    assert_eq!(st.anim_target, floating_target_height(4));

    // Smart shortened paths (always retain drive letter)
    assert_eq!(short_parent_path(r"D:\Backups", 3), r"D:\Backups");
    assert_eq!(
        short_parent_path(r"C:\Users\Blue\OneDrive\Documentos\Trabajo\2026", 2),
        r"C:\…\Trabajo\2026"
    );

    // Type badges
    assert_eq!(file_type_badge("carpetas", true), "DIR");
    assert_eq!(file_type_badge("informe.pdf", false), "PDF");
    assert_eq!(file_type_badge("main.rs", false), "RS");
    assert_eq!(file_type_badge("README", false), "FILE");

    // Relative time
    let now = 1_700_000_000;
    assert_eq!(format_relative_time(Some(now - 20), now, "2026-12-20 05:00", true), "ahora");
    assert_eq!(format_relative_time(Some(now - 600), now, "2026-12-20 05:00", true), "hace 10 min");
    assert_eq!(format_relative_time(Some(now - 7200), now, "2026-12-20 05:00", true), "hace 2 h");
    assert_eq!(format_relative_time(Some(now - 90_000), now, "2026-12-19 05:00", true), "ayer");
    assert_eq!(
        format_relative_time(Some(now - 10 * 86_400), now, "2026-12-10 05:00", true),
        "10 dic 2026"
    );
    assert_eq!(format_relative_time(Some(now - 90_000), now, "2026-12-19 05:00", false), "yesterday");

    // Query match highlighting (multi-word, merged, UTF-8 safe & case-insensitive)
    assert_eq!(
        find_query_match_ranges("Informe_2026.pdf", "informe"),
        vec![(0, 7)]
    );
    assert_eq!(
        find_query_match_ranges("ChatGPT Image 2026.png", "chatgpt png"),
        vec![(0, 7), (19, 22)]
    );
    assert_eq!(
        find_query_match_ranges("ChatGPT Image.png", "chat gpt"),
        vec![(0, 7)]
    );
    assert_eq!(
        find_query_match_ranges("niño_feliz.png", "niño png"),
        vec![(0, 5), (12, 15)]
    );
    assert!(find_query_match_ranges("reporte.docx", "xyz").is_empty());
}

#[test]
fn floating_entrance_spring_and_center_expand_curves() {
    // Default is SpringPop
    let mut st = AppState::new(WindowMode::Hidden);
    assert_eq!(st.floating_entrance_style, FloatingEntranceStyle::SpringPop);
    st.on_global_hotkey();
    assert!(st.entrance_active);

    // SpringPop: starts at 0.92, overshoots > 1.0 mid-way, settles cleanly at 1.0
    let s0 = eval_floating_entrance(FloatingEntranceStyle::SpringPop, 0.0);
    assert!((s0.scale - 0.92).abs() < 0.001);
    assert_eq!(s0.alpha, 0.0);
    let s_mid = eval_floating_entrance(FloatingEntranceStyle::SpringPop, 0.42);
    assert!(s_mid.scale > 1.0, "expected spring overshoot, got {}", s_mid.scale);
    let s_end = eval_floating_entrance(FloatingEntranceStyle::SpringPop, 1.0);
    assert_eq!(s_end.scale, 1.0);
    assert_eq!(s_end.alpha, 1.0);

    // CenterExpand: starts at 0.45 width, expands monotonically to 1.0 without scale change
    let c0 = eval_floating_entrance(FloatingEntranceStyle::CenterExpand, 0.0);
    assert!((c0.width_frac - 0.45).abs() < 0.001);
    assert_eq!(c0.scale, 1.0);
    let c_mid = eval_floating_entrance(FloatingEntranceStyle::CenterExpand, 0.3);
    assert!(c_mid.width_frac > c0.width_frac && c_mid.width_frac < 1.0);
    let c_end = eval_floating_entrance(FloatingEntranceStyle::CenterExpand, 1.0);
    assert_eq!(c_end.width_frac, 1.0);
    assert_eq!(c_end.alpha, 1.0);
}

#[test]
fn floating_row_action_focus_left_right_navigation() {
    let mut st = AppState::new(WindowMode::FloatingBar);
    st.rows = vec![ResultRow {
        drive: b'C',
        entry_idx: 1,
        name: "ChatGPT.png".into(),
        parent_path: r"C:\Users\Blue\Pictures".into(),
        is_dir: false,
    }];
    // Before selecting a row, arrows stay in text input
    assert!(!st.step_action_focus(1));
    assert!(!st.step_action_focus(-1));

    // After selecting a row, Right -> Reveal -> Copy; Left -> Reveal -> None
    st.move_selection(0);
    assert!(st.has_user_selection);
    assert_eq!(st.action_focus, RowActionFocus::None);

    assert!(st.step_action_focus(1));
    assert_eq!(st.action_focus, RowActionFocus::Reveal);

    assert!(st.step_action_focus(1));
    assert_eq!(st.action_focus, RowActionFocus::Copy);

    assert!(st.step_action_focus(-1));
    assert_eq!(st.action_focus, RowActionFocus::Reveal);

    assert!(st.step_action_focus(-1));
    assert_eq!(st.action_focus, RowActionFocus::None);

    // Moving vertically resets action focus
    st.step_action_focus(1);
    st.move_selection(1);
    assert_eq!(st.action_focus, RowActionFocus::None);
}

#[test]
fn dynamic_column_order_and_reorder() {
    use desktop_search_ui::config::TableColumn as C;

    let mut cfg = AppConfig::default();
    assert_eq!(
        cfg.visible_columns(),
        vec![C::Name, C::Location, C::Size, C::Modified]
    );

    // Move Location before Name
    cfg.move_column(C::Location, 0);
    assert_eq!(
        cfg.visible_columns(),
        vec![C::Location, C::Name, C::Size, C::Modified]
    );

    // Move Name to the very end
    cfg.move_column(C::Name, 4);
    assert_eq!(
        cfg.visible_columns(),
        vec![C::Location, C::Size, C::Modified, C::Name]
    );

    // Resizing Size persists inside TableColumnWidths
    cfg.col_widths.set(C::Size, 220);
    assert_eq!(cfg.col_widths.get(C::Size), 220);
}

#[test]
fn multivolume_scan_progress_open_in_main_and_highlight_skips_path_tokens() {
    use desktop_search_ui::shortcuts::{
        resolve_shortcut, KeyEvent, LogicalKey as K, ShortcutCommand as C,
    };
    use file_index_core::ipc::FilterKind;

    // Multi-volume ScanProgress keeps scanning=true until every active drive reaches 100%
    let mut st = AppState::new(WindowMode::MainWindow);
    st.on_scan_progress(b'C', 40, 100_000);
    assert!(st.scanning);
    assert_eq!(st.scan_percent, 40);
    st.on_scan_progress(b'D', 80, 150_000);
    assert!(st.scanning);
    assert_eq!(st.scan_percent, 60);
    st.on_scan_progress(b'D', 100, 160_000);
    assert!(st.scanning);
    assert_eq!(st.scan_percent, 40);
    st.on_scan_progress(b'C', 100, 200_000);
    assert!(!st.scanning);
    assert_eq!(st.scan_percent, 100);
    assert_eq!(st.total_entries, 200_000);

    // Ctrl+Shift+Enter resolves to OpenInMain
    assert_eq!(
        resolve_shortcut(KeyEvent {
            key: K::Enter,
            primary: true,
            word_mod: true,
            shift: true,
            alt: false,
        }),
        Some(C::OpenInMain)
    );

    // on_open_main_window preserves query/filter/scroll_offset/selected_row and clears FloatingBar state
    let mut f_st = AppState::new(WindowMode::FloatingBar);
    f_st.query = "C: .pdf".into();
    f_st.filter = FilterKind::Documents;
    f_st.scroll_offset = 12;
    f_st.selected_row = 3;
    f_st.action_focus = RowActionFocus::Copy;
    f_st.entrance_active = true;
    assert_eq!(f_st.on_open_main_window(), UiAction::ShowMainWindow);
    assert_eq!(f_st.mode, WindowMode::MainWindow);
    assert_eq!(f_st.query, "C: .pdf");
    assert_eq!(f_st.filter, FilterKind::Documents);
    assert_eq!(f_st.scroll_offset, 12);
    assert_eq!(f_st.selected_row, 3);
    assert_eq!(f_st.action_focus, RowActionFocus::None);
    assert!(!f_st.entrance_active);

    // find_query_match_ranges skips drive, path, negation, and OR separator tokens
    assert_eq!(
        find_query_match_ranges("notepad.exe", "C: docs/contrato !temp notepad"),
        vec![(0, 7)]
    );
    assert!(find_query_match_ranges("contrato.pdf", "C: docs/contrato !pdf").is_empty());

    // Diacritic-insensitive highlight preserves exact UTF-8 byte offsets
    assert_eq!(
        find_query_match_ranges("niño_feliz.png", "nino png"),
        vec![(0, 5), (12, 15)]
    );
    assert_eq!(
        find_query_match_ranges("Álbum de cámara", "album camara"),
        vec![(0, 6), (10, 17)]
    );
}

#[test]
fn main_window_geometry_roundtrip_and_defaults() {
    let dir = tempdir().unwrap();
    let cfg_path = dir.path().join("geom_config.toml");

    // Backward compat: old config without [main_window] loads cleanly
    std::fs::write(&cfg_path, "language = \"Es\"\n").unwrap();
    let legacy = AppConfig::load_from(&cfg_path);
    assert_eq!(legacy.main_window.width_dip, None);
    assert_eq!(legacy.main_window.height_dip, None);
    assert_eq!(legacy.main_window.x, None);
    assert_eq!(legacy.main_window.y, None);
    assert!(!legacy.main_window.maximized);

    // Roundtrip saved custom dimensions and position
    let mut cfg = AppConfig::default();
    cfg.main_window.width_dip = Some(1120);
    cfg.main_window.height_dip = Some(740);
    cfg.main_window.x = Some(180);
    cfg.main_window.y = Some(95);
    cfg.main_window.maximized = true;
    cfg.save_to(&cfg_path).unwrap();

    let loaded = AppConfig::load_from(&cfg_path);
    assert_eq!(loaded.main_window, cfg.main_window);
    assert_eq!(
        loaded.open_main_hotkey.display_label(),
        "Ctrl+Shift+Enter"
    );

    let st = AppState::new(WindowMode::MainWindow);
    assert_eq!(st.h_scroll_offset, 0.0);

    // Every TableColumn maps exhaustively to a SortColumn via the single const fn
    use desktop_search_ui::config::TableColumn;
    assert_eq!(TableColumn::Name.sort_column(), SortColumn::Name);
    assert_eq!(TableColumn::Location.sort_column(), SortColumn::Location);
    assert_eq!(TableColumn::Type.sort_column(), SortColumn::Type);
    assert_eq!(TableColumn::Size.sort_column(), SortColumn::Size);
    assert_eq!(TableColumn::Modified.sort_column(), SortColumn::Modified);
}

#[test]
fn quicklook_pipe_formatting_and_v12_config_defaults() {
    use desktop_search_ui::quicklook::{format_pipe_message, format_pipe_name, QuickLookCommand};

    assert_eq!(
        format_pipe_name("S-1-5-21-100"),
        r"\\.\pipe\QuickLook.App.Pipe.S-1-5-21-100"
    );
    assert_eq!(
        format_pipe_message(QuickLookCommand::Toggle, r"C:\Docs\foto.png"),
        "QuickLook.App.PipeMessages.Toggle|C:\\Docs\\foto.png\n"
    );
    assert_eq!(
        format_pipe_message(QuickLookCommand::Switch, r"D:\Música\track.mp3"),
        "QuickLook.App.PipeMessages.Switch|D:\\Música\\track.mp3\n"
    );

    let dir = tempdir().unwrap();
    let cfg_path = dir.path().join("v11_legacy.toml");
    std::fs::write(&cfg_path, "language = \"Es\"\n").unwrap();
    let loaded = AppConfig::load_from(&cfg_path);
    assert_eq!(loaded.preview_hotkey.display_label(), "Ctrl+Space");
    assert!(loaded.preview_follow_selection);
}

#[test]
fn preview_session_resets_when_floating_bar_hides() {
    let mut st = AppState::new(WindowMode::FloatingBar);
    st.focused = true;
    st.query = "reporte".into();
    st.preview_session_active = true;

    // Escape hides FloatingBar and resets preview session
    assert_eq!(st.on_escape(), UiAction::HideWindow);
    assert_eq!(st.mode, WindowMode::Hidden);
    assert!(!st.preview_session_active);

    // Global hotkey hiding focused FloatingBar resets preview session
    st.mode = WindowMode::FloatingBar;
    st.focused = true;
    st.preview_session_active = true;
    assert_eq!(st.on_global_hotkey(), UiAction::HideWindow);
    assert!(!st.preview_session_active);

    // Focus lost on empty FloatingBar hides and resets preview session
    st.mode = WindowMode::FloatingBar;
    st.query.clear();
    st.preview_session_active = true;
    assert_eq!(st.on_focus_lost(), UiAction::HideWindow);
    assert!(!st.preview_session_active);

    // Successful launch from FloatingBar hides and resets preview session
    st.mode = WindowMode::FloatingBar;
    st.query = "a".into();
    st.preview_session_active = true;
    assert_eq!(st.on_launch_result(true, None), UiAction::HideWindow);
    assert!(!st.preview_session_active);
}

#[test]
fn folder_tree_projection_and_count_cache_cap() {
    use desktop_search_ui::folder_tree::{project_rows, DisplayRow, ExpandedFolder, InlineChildRow};
    use desktop_search_ui::metadata::FileMeta;
    use desktop_search_ui::state::MAX_FOLDER_COUNT_CACHE;

    let rows = vec![
        ResultRow { drive: b'C', entry_idx: 1, name: "Docs".into(), parent_path: r"C:\".into(), is_dir: true },
        ResultRow { drive: b'C', entry_idx: 2, name: "other.txt".into(), parent_path: r"C:\".into(), is_dir: false },
    ];
    let exp = ExpandedFolder {
        origin_full_path: r"C:\Docs".into(),
        parent_full_path: r"C:\Docs".into(),
        parent_stack: Vec::new(),
        children: vec![
            InlineChildRow { name: "a.pdf".into(), full_path: r"C:\Docs\a.pdf".into(), is_dir: false, meta: FileMeta::default() },
            InlineChildRow { name: "b.pdf".into(), full_path: r"C:\Docs\b.pdf".into(), is_dir: false, meta: FileMeta::default() },
        ],
        has_more: true,
        error_msg: None,
        selected_child: Some(0),
        inline_scroll: 0,
    };
    let proj = project_rows(&rows, Some(&exp), 10);
    assert!(matches!(proj[0], DisplayRow::Result { row_idx: 0, .. }));
    assert!(matches!(proj[1], DisplayRow::InlineChild { child_idx: 0, .. }));
    assert!(matches!(proj[2], DisplayRow::InlineChild { child_idx: 1, .. }));
    assert!(matches!(proj[3], DisplayRow::InlineOverflow { .. }));
    assert!(matches!(proj[4], DisplayRow::Result { row_idx: 1, .. }));

    // Nested subfolder keeps anchored under origin_full_path and renders InlineBack row
    let nested = ExpandedFolder {
        origin_full_path: r"C:\Docs".into(),
        parent_full_path: r"C:\Docs\Sub".into(),
        parent_stack: vec![r"C:\Docs".into()],
        children: vec![
            InlineChildRow { name: "deep.txt".into(), full_path: r"C:\Docs\Sub\deep.txt".into(), is_dir: false, meta: FileMeta::default() },
        ],
        has_more: false,
        error_msg: None,
        selected_child: Some(0),
        inline_scroll: 0,
    };
    let nproj = project_rows(&rows, Some(&nested), 9);
    assert!(matches!(nproj[0], DisplayRow::Result { row_idx: 0, .. }));
    assert!(matches!(nproj[1], DisplayRow::InlineBack { label: "Sub" }));
    assert!(matches!(nproj[2], DisplayRow::InlineChild { child_idx: 0, .. }));
    assert!(matches!(nproj[3], DisplayRow::Result { row_idx: 1, .. }));

    let mut st = AppState::new(WindowMode::MainWindow);
    st.index_gen = 5;
    assert!(!st.insert_folder_count(b'C', 1, 4, 1, 0)); // stale gen rejected
    for i in 0..MAX_FOLDER_COUNT_CACHE {
        assert!(st.insert_folder_count(b'C', i as u32, 5, i as u64, 0));
    }
    assert_eq!(st.folder_counts.len(), MAX_FOLDER_COUNT_CACHE);
    // Inserting 65th clears cache before inserting
    assert!(st.insert_folder_count(b'C', 999, 5, 10, 2));
    assert_eq!(st.folder_counts.len(), 1);
}

#[test]
fn multiselect_history_path_highlight_and_export_helpers() {
    use desktop_search_ui::config::{QueryHistory, MAX_RECENT_QUERIES};
    use desktop_search_ui::export::{csv_escape, write_rows_csv, write_rows_txt};
    use desktop_search_ui::format_helpers::find_path_match_ranges;

    // Multi-select survives scroll and supports toggle, range, and select-all
    let mut st = AppState::new(WindowMode::MainWindow);
    st.rows = vec![
        ResultRow { drive: b'C', entry_idx: 1, name: "a.txt".into(), parent_path: r"C:\D".into(), is_dir: false },
        ResultRow { drive: b'C', entry_idx: 2, name: "b.txt".into(), parent_path: r"C:\D".into(), is_dir: false },
        ResultRow { drive: b'C', entry_idx: 3, name: "c.txt".into(), parent_path: r"C:\D".into(), is_dir: false },
    ];
    st.select_single_path(r"C:\D\a.txt".into(), Some(0));
    st.select_range_rows(2);
    assert_eq!(st.selected_paths.len(), 3);
    st.scroll_offset = 10;
    assert_eq!(st.selected_paths.len(), 3); // survives scroll
    st.toggle_select_path(r"C:\D\b.txt".into(), Some(1));
    assert_eq!(st.selected_paths.len(), 2);
    st.select_all_loaded_rows();
    assert_eq!(st.selected_paths.len(), 3);

    // QueryHistory LRU deduplication, cap at 25, roundtrip, and Escape priority in FloatingBar
    let dir = tempdir().unwrap();
    let h_path = dir.path().join("history.txt");
    let mut hist = QueryHistory::default();
    for i in 0..30 {
        hist.push(&format!("q{i}"));
    }
    assert_eq!(hist.entries.len(), MAX_RECENT_QUERIES);
    assert_eq!(hist.entries[0], "q29");
    hist.push("Q20");
    assert_eq!(hist.entries[0], "Q20");
    assert_eq!(hist.entries.len(), MAX_RECENT_QUERIES);
    hist.save_to(&h_path).unwrap();
    assert_eq!(QueryHistory::load_from(&h_path), hist);

    let mut fst = AppState::new(WindowMode::FloatingBar);
    fst.rows = st.rows.clone();
    fst.select_range_from_anchor(0, 2);
    assert_eq!(fst.selected_paths.len(), 3);
    assert_eq!(fst.on_escape(), UiAction::None); // Escape clears multi-select before hiding FloatingBar
    assert!(fst.selected_paths.is_empty());
    assert_eq!(fst.mode, WindowMode::FloatingBar);
    fst.history = hist;
    assert!(fst.open_history());
    assert_eq!(fst.on_escape(), UiAction::None); // Escape closes history before hiding FloatingBar
    assert!(!fst.history_open);
    assert_eq!(fst.mode, WindowMode::FloatingBar);

    // find_path_match_ranges respects quotes, accents, drive, and negation
    let r1 = find_path_match_ranges(r"C:\Program Files\App", r#""C:\Program Files""#);
    assert_eq!(r1, vec![(0, 16)]);
    let r2 = find_path_match_ranges(r"D:\Imágenes\Cámara", "imagenes/camara");
    assert_eq!(r2.len(), 1);
    assert_eq!(&r"D:\Imágenes\Cámara"[r2[0].0..r2[0].1], r"Imágenes\Cámara");
    assert!(find_path_match_ranges(r"C:\Docs\a", "!path:Docs").is_empty());

    // CSV/TXT export escaping and UTF-8 BOM
    assert_eq!(csv_escape("plain"), "plain");
    assert_eq!(csv_escape("a,b\"c"), "\"a,b\"\"c\"");
    let exp_rows = vec![ResultRow {
        drive: b'C',
        entry_idx: 1,
        name: "niño, \"final\".txt".into(),
        parent_path: r"C:\Docs".into(),
        is_dir: false,
    }];
    let mut csv_buf = Vec::new();
    write_rows_csv(&mut csv_buf, &exp_rows, true, true).unwrap();
    assert!(csv_buf.starts_with(b"\xEF\xBB\xBF"));
    let csv_str = String::from_utf8(csv_buf[3..].to_vec()).unwrap();
    assert!(csv_str.starts_with("Nombre,Ubicacion,Tipo,RutaCompleta\r\n"));
    assert!(csv_str.contains("\"niño, \"\"final\"\".txt\""));

    let mut txt_buf = Vec::new();
    write_rows_txt(&mut txt_buf, &exp_rows).unwrap();
    assert_eq!(
        String::from_utf8(txt_buf).unwrap(),
        "C:\\Docs\\niño, \"final\".txt\r\n"
    );
}

#[test]
fn safety_protocols_backup_restart_guard_path_guards_and_ipc_hello() {
    use desktop_search_ui::crash_guard::allow_auto_restart;
    use desktop_search_ui::folder_tree::{can_drill_into, is_reserved_windows_name, MAX_FOLDER_DEPTH};
    use file_index_core::ipc::{decode_frame, encode_frame, ClientRequest, ServiceEvent, IPC_PROTOCOL_VERSION};

    // 1. Auto-restart anti-loop guard: max 2 restarts per 60s window
    let (ok1, h1) = allow_auto_restart(&[], 100, 60, 2);
    assert!(ok1 && h1 == vec![100]);
    let (ok2, h2) = allow_auto_restart(&h1, 120, 60, 2);
    assert!(ok2 && h2 == vec![100, 120]);
    let (ok3, h3) = allow_auto_restart(&h2, 130, 60, 2);
    assert!(!ok3 && h3 == vec![100, 120]);
    let (ok4, h4) = allow_auto_restart(&h3, 180, 60, 2);
    assert!(ok4 && h4 == vec![120, 180]);

    // 2. Reserved Windows device names & cycle/depth guards
    assert!(is_reserved_windows_name("CON"));
    assert!(is_reserved_windows_name("nul.txt"));
    assert!(is_reserved_windows_name("com1"));
    assert!(is_reserved_windows_name(r"\\.\PhysicalDrive0"));
    assert!(!is_reserved_windows_name("console.rs"));
    assert!(!is_reserved_windows_name("document.pdf"));
    assert!(!can_drill_into(r"C:\Docs", &[], r"C:\Docs"));
    assert!(!can_drill_into(r"C:\Docs", &[r"C:\Docs\Sub".into()], r"C:\Docs\Sub\"));
    let deep: Vec<String> = (0..MAX_FOLDER_DEPTH).map(|i| format!(r"C:\d{i}")).collect();
    assert!(!can_drill_into(r"C:\root", &deep, r"C:\root\next"));
    assert!(can_drill_into(r"C:\Docs", &[r"C:\Docs".into()], r"C:\Docs\Sub"));

    // 3. Config `.toml.bak` backup creation and automatic fallback recovery
    let dir = tempfile::tempdir().unwrap();
    let cfg_path = dir.path().join("config.toml");
    let cfg = AppConfig {
        close_exits_app: true,
        ..Default::default()
    };
    cfg.save_to(&cfg_path).unwrap();
    // Second save creates `.toml.bak` from the previous valid config
    cfg.save_to(&cfg_path).unwrap();
    let bak_path = cfg_path.with_extension("toml.bak");
    assert!(bak_path.exists());
    // Corrupt primary file -> loader recovers from `.toml.bak`
    std::fs::write(&cfg_path, ":::corrupted toml:::").unwrap();
    let recovered = AppConfig::load_from(&cfg_path);
    assert!(recovered.close_exits_app);

    // 4. IPC Hello / HelloReply handshake roundtrip
    let req_bytes = encode_frame(&ClientRequest::Hello { version: IPC_PROTOCOL_VERSION }).unwrap();
    let decoded_req: ClientRequest = decode_frame(&req_bytes[4..]).unwrap();
    assert_eq!(decoded_req, ClientRequest::Hello { version: IPC_PROTOCOL_VERSION });
    let rep_bytes = encode_frame(&ServiceEvent::HelloReply {
        version: IPC_PROTOCOL_VERSION,
        compatible: true,
    })
    .unwrap();
    let decoded_rep: ServiceEvent = decode_frame(&rep_bytes[4..]).unwrap();
    assert_eq!(
        decoded_rep,
        ServiceEvent::HelloReply {
            version: IPC_PROTOCOL_VERSION,
            compatible: true,
        }
    );
}

#[test]
fn app_launcher_hybrid_prefix_store_and_frecency() {
    use desktop_search_ui::apps::{
        match_apps, normalize_app_prefix, parse_app_prefix, AppUsageTracker, InstalledApp,
        MAX_HYBRID_APPS,
    };
    use file_index_core::relevance::is_noisy_executable;

    // 1. Configurable prefix parsing & normalization
    assert_eq!(parse_app_prefix("> spotify", ">"), Some("spotify"));
    assert_eq!(parse_app_prefix("  @calc", "@"), Some("calc"));
    assert_eq!(parse_app_prefix("spotify", ">"), None);
    assert_eq!(parse_app_prefix(">", ">"), Some(""));
    assert_eq!(normalize_app_prefix("   "), ">");
    assert_eq!(normalize_app_prefix("  app: "), "app:");

    // 2. Noisy installer/uninstaller detection
    assert!(is_noisy_executable("uninstall.exe"));
    assert!(is_noisy_executable("vc_redist.x64.exe"));
    assert!(is_noisy_executable("crashhandler64.exe"));
    assert!(!is_noisy_executable("Spotify.exe"));
    assert!(!is_noisy_executable("VALORANT.exe"));

    // 3. Hybrid vs app-only matching + acronym + Store apps + frecency boost
    let catalog = vec![
        InstalledApp::new("Blender".into(), "Blender.App".into(), false),
        InstalledApp::new("Blender 4.2".into(), "Blender42.App".into(), false),
        InstalledApp::new("Blend Studio".into(), "BlendStudio.Store!App".into(), true),
        InstalledApp::new("Visual Studio Code".into(), "VSCode.App".into(), false),
        InstalledApp::new("Calculadora".into(), "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App".into(), true),
    ];

    let mut usage = AppUsageTracker::default();
    let now = 1_800_000_000u64;

    // Hybrid mode returns at most MAX_HYBRID_APPS (2) strong hits
    let hybrid = match_apps(&catalog, "blend", &usage, now, 10, true);
    assert_eq!(hybrid.len(), MAX_HYBRID_APPS);
    assert_eq!(hybrid[0].name, "Blender");

    // Acronym search matches "Visual Studio Code"
    let acro = match_apps(&catalog, "vsc", &usage, now, 10, true);
    assert_eq!(acro[0].name, "Visual Studio Code");

    // Microsoft Store app launches cleanly in app-only mode (`>` empty lists all)
    let all_apps = match_apps(&catalog, "", &usage, now, 50, false);
    assert_eq!(all_apps.len(), catalog.len());

    // Frecency pushes repeatedly launched app to #1
    for _ in 0..5 {
        usage.record_launch("BlendStudio.Store!App", now);
    }
    let boosted = match_apps(&catalog, "blend", &usage, now, 10, false);
    assert_eq!(boosted[0].name, "Blend Studio");

    // Persistence roundtrip
    let dir = tempfile::tempdir().unwrap();
    let usage_path = dir.path().join("app_usage.txt");
    usage.save_to(&usage_path).unwrap();
    let loaded = AppUsageTracker::load_from(&usage_path);
    assert!(loaded.frecency_score("BlendStudio.Store!App", now) > 10.0);
}

#[test]
fn settings_cascade_safe_triangle_hex_and_custom_themes() {
    use desktop_search_ui::config::ThemeMode;
    use desktop_search_ui::settings_cascade::{
        eval_main_menu_spring, parse_user_hex, point_in_triangle, SafeTriangle,
        SettingsCascadeState, SettingsCategory,
    };
    use std::time::Instant;

    // 1. Safe triangle blocks diagonal glide into submenu edge, allows vertical drop outside
    assert!(point_in_triangle((150.0, 120.0), (100.0, 100.0), (220.0, 80.0), (220.0, 300.0)));
    assert!(!point_in_triangle((100.0, 260.0), (100.0, 100.0), (220.0, 80.0), (220.0, 300.0)));
    let tri = SafeTriangle::toward_submenu(100.0, 100.0, 220.0, 80.0, 500.0, 300.0, true);
    assert!(tri.contains_active(160.0, 130.0, Instant::now()));

    // 2. User hex parsing & normalization
    assert_eq!(parse_user_hex("1a2b3c"), Some("#1A2B3C".to_string()));
    assert_eq!(parse_user_hex("#f0a"), Some("#FF00AA".to_string()));
    assert_eq!(parse_user_hex("#ZZZZZZ"), None);
    assert_eq!(parse_user_hex("#12345"), None);

    // 3. Spring curve starts subtle and settles at (1, 1)
    let (s0, a0) = eval_main_menu_spring(0.0);
    let (s1, a1) = eval_main_menu_spring(1.0);
    assert!(s0 < 1.0 && a0 < 0.01);
    assert!((s1 - 1.0).abs() < 0.001 && (a1 - 1.0).abs() < 0.001);

    // 4. Cascade state transitions: main spring -> category fade -> level-2 presets/picker mutual exclusion
    let mut cfg_for_cs = AppConfig::default();
    let mut cs = SettingsCascadeState::default();
    cs.open_main();
    assert!(cs.main_open);
    cs.select_category(SettingsCategory::Themes, true);
    assert_eq!(cs.active_category, Some(SettingsCategory::Themes));
    cs.toggle_presets(&cfg_for_cs);
    assert!(cs.presets_open && cs.presets_target_alpha > 0.9);
    assert!(cs.hover_locked_by_level2());
    cs.toggle_picker(desktop_search_ui::config::ColorTokenTarget::Accent, &cfg_for_cs);
    assert!(cs.picker_open && cs.presets_target_alpha == 0.0);
    for _ in 0..30 {
        cs.tick(16.0);
    }
    assert!(!cs.presets_open && cs.picker_open && (cs.picker_alpha - 1.0).abs() < 0.01);

    // Dynamic `Update ●` category slot strictly between Shortcuts and More
    assert_eq!(
        SettingsCategory::visible_categories(false),
        &[
            SettingsCategory::Themes,
            SettingsCategory::Language,
            SettingsCategory::Shortcuts,
            SettingsCategory::More,
        ]
    );
    assert_eq!(
        SettingsCategory::visible_categories(true),
        &[
            SettingsCategory::Themes,
            SettingsCategory::Language,
            SettingsCategory::Shortcuts,
            SettingsCategory::Update,
            SettingsCategory::More,
        ]
    );

    // Persistent HSV keeps hue when dragging to pure white or black (no snap-to-red bug)
    cs.sync_single_picker_hsv(desktop_search_ui::config::ColorTokenTarget::Accent, "#3B82F6");
    let orig_hue = cs.picker_hsv[0].0;
    cs.sync_single_picker_hsv(desktop_search_ui::config::ColorTokenTarget::Accent, "#FFFFFF");
    assert!((cs.picker_hsv[0].0 - orig_hue).abs() < 0.5);
    cs.sync_single_picker_hsv(desktop_search_ui::config::ColorTokenTarget::Accent, "#000000");
    assert!((cs.picker_hsv[0].0 - orig_hue).abs() < 0.5);

    // ThemeSnapshot rollback restores prior palette with zero disk writes
    let orig_accent = cfg_for_cs.custom_accent.clone();
    cs.toggle_presets(&cfg_for_cs);
    cfg_for_cs.set_custom_color(desktop_search_ui::config::ColorTokenTarget::Accent, "#FF00AA".into());
    assert!(cs.cancel_presets_preview(&mut cfg_for_cs));
    assert_eq!(cfg_for_cs.custom_accent, orig_accent);

    // Hold-to-delete progress starts at 0 and reaches 1 after HOLD_DELETE_MS (mouse & Enter key)
    use desktop_search_ui::settings_cascade::{
        DeletingTheme, TrashHoldSource, TrashHoldState, DELETE_FADE_MS,
    };
    let started = Instant::now();
    cs.trash_hold = Some(TrashHoldState {
        idx: 0,
        name: "Test".into(),
        started_at: started,
        source: TrashHoldSource::EnterKey,
    });
    assert!(cs.trash_hold_progress(0, started) < 0.05);
    assert_eq!(cs.trash_hold_progress(1, started), 0.0);
    assert_eq!(
        cs.trash_hold_progress(0, started + std::time::Duration::from_millis(1700)),
        1.0
    );
    cs.trash_hold = None;

    // Fade-out animation smoothly lowers opacity and fires take_finished_delete once complete
    cs.deleting_theme = Some(DeletingTheme {
        name: "Test".into(),
        elapsed_ms: 0.0,
    });
    assert!((cs.deleting_row_alpha("test") - 1.0).abs() < 0.001);
    cs.tick(DELETE_FADE_MS * 0.5);
    let mid_alpha = cs.deleting_row_alpha("Test");
    assert!(mid_alpha > 0.1 && mid_alpha < 0.5);
    assert!(cs.take_finished_delete().is_none());
    cs.tick(DELETE_FADE_MS);
    assert_eq!(cs.take_finished_delete().as_deref(), Some("Test"));
    assert!(cs.deleting_theme.is_none());

    // Polarity lock keeps Presets list stable while live-previewing
    let mut lock_cfg = AppConfig::default();
    cs.toggle_presets(&lock_cfg);
    assert_eq!(cs.presets_polarity_dark, Some(true));
    assert!(cs.cancel_presets_preview(&mut lock_cfg));
    assert_eq!(cs.presets_polarity_dark, None);

    // Expanding label smoothly interpolates weights [Dark, Light, System]
    cs.snap_mode_index(0);
    assert_eq!(cs.mode_weights, [1.0, 0.0, 0.0]);
    cs.set_mode_target(2);
    cs.tick(48.0);
    assert!(cs.mode_weights[0] > 0.1 && cs.mode_weights[0] < 0.9);
    assert!(cs.mode_weights[2] > 0.1 && cs.mode_weights[2] < 0.9);
    for _ in 0..30 {
        cs.tick(16.0);
    }
    assert_eq!(cs.mode_weights, [0.0, 0.0, 1.0]);

    // 5. Custom theme save / apply / delete + ThemeMode::System sync
    let mut cfg = AppConfig::default();
    cfg.set_custom_color(desktop_search_ui::config::ColorTokenTarget::Accent, "#E11D48".into());
    assert!(cfg.save_custom_theme("Rojo Neón"));
    assert_eq!(cfg.active_preset_label(true), "Rojo Neón");
    cfg.apply_theme_mode(ThemeMode::Light, false);
    assert!(!cfg.is_dark());
    assert!(cfg.apply_custom_theme("rojo neón"));
    assert_eq!(cfg.custom_accent, "#E11D48");
    assert!(cfg.delete_custom_theme("Rojo Neón"));
    assert!(cfg.custom_themes.is_empty());
    assert!(cfg.last_dark_theme.is_none());
    cfg.theme_mode = ThemeMode::System;
    assert!(cfg.sync_system_theme(false));
    assert!(!cfg.is_dark());
    assert!(!cfg.sync_system_theme(false));
}

#[test]
fn polarity_theme_memory_dirty_save_and_updater_helpers() {
    use desktop_search_ui::config::{contrast_text_for, ColorTokenTarget, ThemeMode};
    use desktop_search_ui::settings_cascade::has_unsaved_theme_changes;
    use desktop_search_ui::themes::load_theme_catalog;
    use desktop_search_ui::updater::{
        is_allowed_update_host, is_newer_version, parse_release_json, parse_version_tuple,
        sha256_hex,
    };

    let catalog = load_theme_catalog();

    // 1. Default palette has no unsaved changes; modifying a color enables save
    let mut cfg = AppConfig::default();
    assert!(cfg.is_default_palette());
    assert!(!has_unsaved_theme_changes(&cfg, &catalog));
    cfg.set_custom_color(ColorTokenTarget::Accent, "#9333EA".into());
    assert!(has_unsaved_theme_changes(&cfg, &catalog));
    assert!(cfg.save_custom_theme("Púrpura Custom"));
    assert!(!has_unsaved_theme_changes(&cfg, &catalog));

    // 2. Switching Dark -> Light -> Dark remembers custom dark AND light palettes
    cfg.apply_theme_mode(ThemeMode::Light, false);
    assert!(!cfg.is_dark());
    cfg.set_custom_color(ColorTokenTarget::Accent, "#0EA5E9".into());
    cfg.apply_theme_mode(ThemeMode::Dark, true);
    assert!(cfg.is_dark());
    assert_eq!(cfg.custom_accent, "#9333EA");
    cfg.apply_theme_mode(ThemeMode::Light, false);
    assert!(!cfg.is_dark());
    assert_eq!(cfg.custom_accent, "#0EA5E9");

    // 3. Contrast helper returns dark ink on bright yellow, white ink on deep navy
    assert_eq!(contrast_text_for("#EEFF34"), "#18181B");
    assert_eq!(contrast_text_for("#1E3A8A"), "#FFFFFF");

    // 4. Updater version parsing, allowlist, JSON extraction & BCrypt SHA-256
    assert_eq!(parse_version_tuple("v0.2.1"), Some((0, 2, 1)));
    assert_eq!(parse_version_tuple("1.0.0-beta.1"), Some((1, 0, 0)));
    assert!(is_newer_version("v0.2.0", "0.1.9"));
    assert!(!is_newer_version("v0.1.9", "0.1.9"));
    assert!(!is_newer_version("v0.1.8", "0.1.9"));

    assert!(is_allowed_update_host("api.github.com"));
    assert!(is_allowed_update_host("objects.githubusercontent.com"));
    assert!(!is_allowed_update_host("evil.example.com"));

    let sample_json = r####"{
        "tag_name": "v0.2.0",
        "body": "### Novedades\n- Mejoras UX en cascada\n- Auto-updater nativo\n",
        "assets": [
            { "browser_download_url": "https://github.com/Noukah/JustFind/releases/download/v0.2.0/FileSearch-Setup.exe" },
            { "browser_download_url": "https://github.com/Noukah/JustFind/releases/download/v0.2.0/FileSearch-Setup.exe.sha256" }
        ]
    }"####;
    let info = parse_release_json(sample_json).expect("valid release JSON");
    assert_eq!(info.version, "0.2.0");
    assert!(info.setup_url.ends_with("FileSearch-Setup.exe"));
    assert!(info.sha256_url.as_deref().unwrap().ends_with(".sha256"));
    assert!(info.notes.contains("Mejoras UX"));

    // Standard SHA-256 vector for "abc"
    assert_eq!(
        sha256_hex(b"abc").unwrap(),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}

#[test]
fn real_themes_catalog_polarity_filter_and_json_formats() {
    use desktop_search_ui::config::CustomTheme;
    use desktop_search_ui::themes::{
        filter_themes_for_polarity, load_theme_catalog, parse_theme_objects,
    };

    let catalog = load_theme_catalog();
    assert!(catalog.iter().any(|t| t.name == "Catppuccin" && t.is_dark));
    assert!(catalog.iter().any(|t| t.name == "Vesper" && t.is_dark));
    assert!(catalog.iter().any(|t| t.name == "GitHub Light" && !t.is_dark));

    let custom = vec![
        CustomTheme { name: "Mi Oscuro".into(), bg: "#121212".into(), fg: "#EEEEEE".into(), accent: "#FF0055".into() },
        CustomTheme { name: "Mi Claro".into(), bg: "#F5F5F5".into(), fg: "#111111".into(), accent: "#0066CC".into() },
    ];
    let darks = filter_themes_for_polarity(&catalog, &custom, true, true);
    let lights = filter_themes_for_polarity(&catalog, &custom, false, true);
    assert!(darks.iter().all(|t| t.is_dark));
    assert!(lights.iter().all(|t| !t.is_dark));
    assert!(darks.iter().any(|t| t.name == "Mi Oscuro"));
    assert!(!darks.iter().any(|t| t.name == "Mi Claro"));
    assert!(lights.iter().any(|t| t.name == "Mi Claro"));

    // Base16 JSON + Windows Terminal `schemes` JSON parsing
    let base16 = r#"{ "scheme": "Gruvbox Test", "base00": "282828", "base05": "ebdbb2", "base0D": "458588" }"#;
    let parsed_b16 = parse_theme_objects(base16);
    assert_eq!(parsed_b16.len(), 1);
    assert_eq!(parsed_b16[0].0, "Gruvbox Test");
    assert_eq!(parsed_b16[0].1, "#282828");

    let wt = r##"{ "schemes": [ { "name": "WT Custom", "background": "#0C0C0C", "foreground": "#CCCCCC", "blue": "#3B78FF" } ] }"##;
    let parsed_wt = parse_theme_objects(wt);
    assert_eq!(parsed_wt.len(), 1);
    assert_eq!(parsed_wt[0].0, "WT Custom");
    assert_eq!(parsed_wt[0].3, "#3B78FF");
}
