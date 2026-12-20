//! Plain message types exchanged between the platform layer and the view.

/// Tray state mirrored by the view whenever something the tray menu shows
/// (window visibility, toggles, favorites limit) changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrayState {
    pub visible: bool,
    pub topmost: bool,
    pub autostart: bool,
    pub auto_hide: bool,
    pub favorites_limit: i64,
}

impl Default for TrayState {
    fn default() -> Self {
        Self {
            visible: true,
            topmost: false,
            autostart: false,
            auto_hide: true,
            favorites_limit: 12,
        }
    }
}

/// Commands produced by the tray icon / tray menu, the single-instance
/// hand-off and consumed by the view's tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayCommand {
    /// Tray icon click: hide the dock when it is shown, otherwise show it.
    ToggleWindow,
    /// Another instance asked for the dock (single-instance hand-off).
    ShowWindow,
    ToggleTopmost,
    ToggleAutostart,
    ToggleAutoHide,
    SetFavoritesLimit(i64),
    OpenDataDir,
    Quit,
}

/// Outcome of an outbound OLE file drag started from the dock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DragOutcome {
    /// The drop target copied the files; the vault originals stay.
    Copy,
    /// The drop target moved the files; vault records must be finalized.
    Move,
    /// The drag was cancelled or dropped nowhere.
    Canceled,
}
