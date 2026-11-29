use std::collections::BTreeSet;

#[derive(Clone, Default)]
pub(super) struct Selection {
    pub active: bool,
    pub chosen: BTreeSet<u32>,
    anchor: Option<u32>,
}
impl Selection {
    pub fn remember(&mut self, uid: u32) {
        self.anchor = Some(uid);
    }
    pub fn initial_anchor(&mut self, uid: Option<u32>) {
        if !self.active && self.anchor.is_none() {
            self.anchor = uid;
        }
    }
    pub fn pick(&mut self, visible: &[u32], uid: u32, range: bool, additive: bool) {
        if !self.active
            && additive
            && let Some(anchor) = self.anchor
            && visible.contains(&anchor)
        {
            self.chosen.insert(anchor);
        }
        self.active = true;
        if range
            && let (Some(start), Some(end)) = (
                self.anchor
                    .and_then(|a| visible.iter().position(|v| *v == a)),
                visible.iter().position(|v| *v == uid),
            )
        {
            if !additive {
                self.chosen.clear();
            }
            self.chosen
                .extend(visible[start.min(end)..=start.max(end)].iter().copied());
        } else {
            if !self.chosen.remove(&uid) {
                self.chosen.insert(uid);
            }
            self.anchor = Some(uid);
        }
    }
    pub fn constrain(&mut self, visible: &[u32]) {
        self.chosen.retain(|u| visible.contains(u));
        if self.anchor.is_some_and(|u| !visible.contains(&u)) {
            self.anchor = None;
        }
    }
}

#[test]
fn range_respects_visible_order_and_noncontiguous_uids() {
    let mut selected = Selection::default();
    selected.remember(12);
    selected.pick(&[18, 12, 8, 1], 1, true, false);
    assert_eq!(selected.chosen.into_iter().collect::<Vec<_>>(), [1, 8, 12]);
}

#[test]
fn control_click_extends_the_previously_selected_single_message() {
    let mut selected = Selection::default();
    selected.remember(3);
    selected.pick(&[5, 4, 3], 5, false, true);
    assert_eq!(selected.chosen.iter().copied().collect::<Vec<_>>(), [3, 5]);
    selected.pick(&[5, 4, 3], 3, false, true);
    assert_eq!(selected.chosen.into_iter().collect::<Vec<_>>(), [5]);
}
