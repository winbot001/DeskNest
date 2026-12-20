//! Ctrl / Shift multi-selection semantics ported from the Python dock.

use std::collections::HashSet;

/// Applies a left click on an icon to the current selection.
///
/// * Ctrl toggles the clicked icon and makes it the new anchor.
/// * Shift selects the inclusive range from the anchor to the clicked icon;
///   with no anchor (or an anchor that is no longer visible) it selects just
///   the clicked icon.
/// * A plain click selects only the clicked icon and moves the anchor.
pub fn apply_click(
    selected: &mut HashSet<String>,
    anchor: &mut String,
    order: &[String],
    clicked: &str,
    control: bool,
    shift: bool,
) {
    if control {
        if !selected.remove(clicked) {
            selected.insert(clicked.to_owned());
        }
        *anchor = clicked.to_owned();
    } else if shift && !anchor.is_empty() {
        match (
            order.iter().position(|id| id == anchor),
            order.iter().position(|id| id == clicked),
        ) {
            (Some(start), Some(end)) => {
                let (lo, hi) = if start <= end {
                    (start, end)
                } else {
                    (end, start)
                };
                selected.clear();
                selected.extend(order[lo..=hi].iter().cloned());
            }
            _ => {
                selected.clear();
                selected.insert(clicked.to_owned());
            }
        }
    } else {
        selected.clear();
        selected.insert(clicked.to_owned());
        *anchor = clicked.to_owned();
    }
}

/// Selected ids in the order they are laid out in the grid.
pub fn ordered_ids(order: &[String], selected: &HashSet<String>) -> Vec<String> {
    order
        .iter()
        .filter(|id| selected.contains(id.as_str()))
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn order() -> Vec<String> {
        ["a", "b", "c", "d", "e"]
            .into_iter()
            .map(str::to_owned)
            .collect()
    }

    #[test]
    fn plain_click_replaces_the_selection_and_moves_the_anchor() {
        let mut selected: HashSet<String> = ["a".to_owned(), "c".to_owned()].into();
        let mut anchor = "a".to_owned();
        apply_click(&mut selected, &mut anchor, &order(), "d", false, false);
        assert_eq!(selected, HashSet::from(["d".to_owned()]));
        assert_eq!(anchor, "d");
    }

    #[test]
    fn control_click_toggles_and_moves_the_anchor() {
        let mut selected: HashSet<String> = ["a".to_owned()].into();
        let mut anchor = "a".to_owned();
        apply_click(&mut selected, &mut anchor, &order(), "c", true, false);
        assert_eq!(selected, HashSet::from(["a".to_owned(), "c".to_owned()]));
        assert_eq!(anchor, "c");
        apply_click(&mut selected, &mut anchor, &order(), "a", true, false);
        assert_eq!(selected, HashSet::from(["c".to_owned()]));
        assert_eq!(anchor, "a");
    }

    #[test]
    fn shift_click_selects_the_inclusive_range_in_either_direction() {
        let mut selected = HashSet::new();
        let mut anchor = "b".to_owned();
        apply_click(&mut selected, &mut anchor, &order(), "d", false, true);
        assert_eq!(
            selected,
            HashSet::from(["b".to_owned(), "c".to_owned(), "d".to_owned()])
        );
        assert_eq!(anchor, "b");
        apply_click(&mut selected, &mut anchor, &order(), "a", false, true);
        assert_eq!(selected, HashSet::from(["a".to_owned(), "b".to_owned()]));
    }

    #[test]
    fn shift_without_an_anchor_selects_only_the_clicked_icon() {
        let mut selected = HashSet::from(["c".to_owned()]);
        let mut anchor = String::new();
        apply_click(&mut selected, &mut anchor, &order(), "b", false, true);
        assert_eq!(selected, HashSet::from(["b".to_owned()]));
        assert_eq!(anchor, "b");
    }

    #[test]
    fn control_wins_when_both_modifiers_are_down() {
        let mut selected = HashSet::from(["a".to_owned()]);
        let mut anchor = "c".to_owned();
        apply_click(&mut selected, &mut anchor, &order(), "d", true, true);
        assert_eq!(selected, HashSet::from(["a".to_owned(), "d".to_owned()]));
        assert_eq!(anchor, "d");
    }

    #[test]
    fn ordered_ids_follow_the_grid_order() {
        let selected: HashSet<String> = ["d".to_owned(), "b".to_owned()].into();
        assert_eq!(ordered_ids(&order(), &selected), vec!["b", "d"]);
    }
}
