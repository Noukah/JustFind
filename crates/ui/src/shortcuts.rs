//! Platform-agnostic keyboard shortcut table.
//!
//! Each OS backend translates native key events once into `KeyEvent` using:
//! - `primary`: `Ctrl` on Windows/Linux, `Cmd` (`Super`) on macOS
//! - `word_mod`: `Ctrl` on Windows/Linux, `Option` (`Alt`) on macOS
//! - `shift`: `Shift` on all platforms
//!
//! All shortcut bindings live here in a single table with zero per-OS duplication.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogicalKey {
    Char(char), // ASCII uppercase 'A'..='Z' or ','
    Enter,
    Escape,
    Backspace,
    Delete,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    F5,
    F10,
    F11,
    ContextMenu,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyEvent {
    pub key: LogicalKey,
    /// `Ctrl` on Windows/Linux, `Cmd` on macOS.
    pub primary: bool,
    /// `Ctrl` on Windows/Linux, `Option`/`Alt` on macOS.
    pub word_mod: bool,
    pub shift: bool,
    /// `Alt` on Windows/Linux (separate from macOS `Option` word mod).
    pub alt: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShortcutCommand {
    // Text editing & selection
    SelectAll,
    Copy,
    Cut,
    Paste,
    DeleteBack,
    DeleteForward,
    DeleteWordBack,
    MoveCursorLeft { select: bool },
    MoveCursorRight { select: bool },
    MoveCursorHome { select: bool },
    MoveCursorEnd { select: bool },

    // Result navigation & folder tree
    MoveSelection(isize),
    ExtendSelection(isize),
    SelectAllRows,
    PageMove(isize),
    JumpToStart,
    JumpToEnd,
    ExpandFolder,
    CollapseFolder,
    OpenHistory,

    // Selected file actions
    OpenSelected,
    RevealInFolder,
    CopySelectedPath,
    OpenContextMenu,

    // Window & search
    FocusAndSelectAll,
    RescanIndex,
    ToggleSettings,
    ToggleMaximize,
    OpenInMain,
    Escape,
}

/// Resolves a normalized cross-platform `KeyEvent` into a semantic `ShortcutCommand`.
pub fn resolve_shortcut(ev: KeyEvent) -> Option<ShortcutCommand> {
    use LogicalKey as K;
    use ShortcutCommand as C;

    if ev.alt {
        return match (ev.primary, ev.shift, ev.word_mod, ev.key) {
            (false, false, false, K::Down) => Some(C::OpenHistory),
            _ => None,
        };
    }

    match (ev.primary, ev.shift, ev.word_mod, ev.key) {
        // --- Text editing ---
        (true, false, _, K::Char('S')) | (true, false, _, K::Char('A')) => Some(C::SelectAll),
        (true, true, _, K::Char('A')) => Some(C::SelectAllRows),
        (true, false, _, K::Char('C')) => Some(C::Copy),
        (true, true, _, K::Char('C')) => Some(C::CopySelectedPath),
        (true, false, _, K::Char('X')) => Some(C::Cut),
        (true, false, _, K::Char('V')) => Some(C::Paste),
        (_, false, true, K::Backspace) => Some(C::DeleteWordBack),
        (false, _, false, K::Backspace) => Some(C::DeleteBack),
        (false, _, false, K::Delete) => Some(C::DeleteForward),
        (false, s, false, K::Left) => Some(C::MoveCursorLeft { select: s }),
        (false, s, false, K::Right) => Some(C::MoveCursorRight { select: s }),
        (false, s, false, K::Home) => Some(C::MoveCursorHome { select: s }),
        (false, s, false, K::End) => Some(C::MoveCursorEnd { select: s }),

        // --- Result navigation ---
        (false, false, false, K::Up) => Some(C::MoveSelection(-1)),
        (false, false, false, K::Down) => Some(C::MoveSelection(1)),
        (false, true, false, K::Up) => Some(C::ExtendSelection(-1)),
        (false, true, false, K::Down) => Some(C::ExtendSelection(1)),
        (false, false, false, K::PageUp) => Some(C::PageMove(-1)),
        (false, false, false, K::PageDown) => Some(C::PageMove(1)),
        (true, false, _, K::Home) => Some(C::JumpToStart),
        (true, false, _, K::End) => Some(C::JumpToEnd),

        // --- Selected file actions ---
        (false, false, false, K::Enter) => Some(C::OpenSelected),
        (true, false, _, K::Enter) => Some(C::RevealInFolder),
        (true, true, _, K::Enter) => Some(C::OpenInMain),
        (false, true, false, K::F10) | (false, false, false, K::ContextMenu) => {
            Some(C::OpenContextMenu)
        }

        // --- Window & search ---
        (true, false, _, K::Char('F')) | (true, false, _, K::Char('L')) => {
            Some(C::FocusAndSelectAll)
        }
        (false, false, false, K::F5) | (true, false, _, K::Char('R')) => Some(C::RescanIndex),
        (true, false, _, K::Char(',')) => Some(C::ToggleSettings),
        (false, false, false, K::F11) => Some(C::ToggleMaximize),
        (false, false, false, K::Escape) => Some(C::Escape),

        _ => None,
    }
}
