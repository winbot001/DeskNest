//! Actions dispatched by the native context menus.

use desknest_core::vault::SortMode;
use gpui_kit::Action;

/// One context-menu command. Payloads are the ids the menu was built for, so
/// the action stays deterministic even if the selection changes while the
/// native menu is open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuCommand {
    Open(String),
    RenameItem(String),
    ShowInVault(String),
    Pin(Vec<String>),
    Unpin(Vec<String>),
    MoveTo {
        ids: Vec<String>,
        category_id: String,
    },
    Export(Vec<String>),
    Delete(Vec<String>),
    Sort {
        category_id: String,
        mode: SortMode,
    },
    MoveCategory {
        category_id: String,
        delta: i64,
    },
    RenameCategory(String),
    ChangeCategoryColor(String),
    DeleteCategory(String),
    ResetIconSize,
    /// Used by disabled informational menu rows.
    Noop,
}

impl Action for MenuCommand {
    fn boxed_clone(&self) -> Box<dyn Action> {
        Box::new(self.clone())
    }

    fn partial_eq(&self, action: &dyn Action) -> bool {
        action.as_any().downcast_ref::<Self>() == Some(self)
    }

    fn name(&self) -> &'static str {
        "desknest::MenuCommand"
    }

    fn name_for_type() -> &'static str {
        "desknest::MenuCommand"
    }

    fn build(_: gpui_kit::private::serde_json::Value) -> gpui_kit::Result<Box<dyn Action>> {
        Err(gpui_kit::private::anyhow::anyhow!(
            "DeskNest menu commands are not built from JSON"
        ))
    }
}
