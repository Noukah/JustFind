use everything_core::ipc::{ResultRow, SortColumn, SortOrder};
use everything_ui::config::{parse_hex_rgba, AppConfig, LanguagePref, ThemePreset};
use everything_ui::i18n::{resolve_locale_tag, EN, ES};
use everything_ui::state::{
    AppState, FloatingPhase, UiAction, WindowMode, FLOATING_COMPACT_H, FLOATING_EXPANDED_H,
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

    // Reopen and type text -> Expanded + X visible
    st.on_global_hotkey();
    assert_eq!(st.on_text_changed("rust".into()), UiAction::QueryChanged);
    assert_eq!(st.floating_phase(), FloatingPhase::Expanded);
    assert!(st.show_clear_button());
    assert_eq!(st.anim_target, FLOATING_EXPANDED_H);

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
    assert_eq!(loaded.theme_tokens.bg_window, "#F5F5F7");

    // Corrupt TOML falls back safely to defaults (new Figma DarkUnified #212121)
    std::fs::write(&cfg_path, "not valid toml = [[[").unwrap();
    let fallback = AppConfig::load_from(&cfg_path);
    assert_eq!(fallback, AppConfig::default());
    assert_eq!(fallback.theme_tokens.bg_window, "#212121");

    // Column sort toggle
    let mut st = AppState::new(WindowMode::MainWindow);
    assert_eq!(st.toggle_sort(SortColumn::Name), UiAction::QueryChanged);
    assert_eq!(st.sort_col, SortColumn::Name);
    assert_eq!(st.sort_order, SortOrder::Asc);
    st.toggle_sort(SortColumn::Name);
    assert_eq!(st.sort_order, SortOrder::Desc);

    let (r, g, b, a) = parse_hex_rgba("#212121");
    assert!((r - 0x21 as f32 / 255.0).abs() < 0.01);
    assert!((g - 0x21 as f32 / 255.0).abs() < 0.01);
    assert!((b - 0x21 as f32 / 255.0).abs() < 0.01);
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
    use everything_ui::shortcuts::{resolve_shortcut, KeyEvent, LogicalKey as K, ShortcutCommand as C};

    let primary = |key| KeyEvent { key, primary: true, word_mod: true, shift: false };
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
        resolve_shortcut(KeyEvent { key: K::Char('C'), primary: true, word_mod: true, shift: true }),
        Some(C::CopySelectedPath)
    );
    assert_eq!(
        resolve_shortcut(KeyEvent { key: K::Backspace, primary: false, word_mod: true, shift: false }),
        Some(C::DeleteWordBack)
    );
    assert_eq!(
        resolve_shortcut(KeyEvent { key: K::F10, primary: false, word_mod: false, shift: true }),
        Some(C::OpenContextMenu)
    );
    assert_eq!(
        resolve_shortcut(KeyEvent { key: K::F5, primary: false, word_mod: false, shift: false }),
        Some(C::RescanIndex)
    );
    assert_eq!(
        resolve_shortcut(KeyEvent { key: K::F11, primary: false, word_mod: false, shift: false }),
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
