//! Resolve mail table and float layout in the embedded Blitz reader.
use blitz_dom::{QualName, ns};
use blitz_html::HtmlDocument;

const BORDERLESS: &str = "data-gds-borderless";

pub(super) struct MailLayout {
    table_cells: Vec<(usize, bool)>,
}

impl MailLayout {
    pub(super) fn new(doc: &mut HtmlDocument) -> Self {
        let cells = doc
            .query_selector_all("td, th")
            .expect("static cell selector");
        // HTML centers the table box itself. A UA rule keeps sender margins in control.
        doc.add_user_agent_stylesheet(&format!(
            r#"[{BORDERLESS}] {{ border-width: 0 !important }}
               table[align="center" i] {{ margin-inline: auto }}"#
        ));
        Self {
            table_cells: cells.into_iter().map(|id| (id, false)).collect(),
        }
    }

    pub(super) fn resolve(&mut self, doc: &mut HtmlDocument, now: f64) {
        if !self.table_cells.is_empty() {
            doc.resolve_stylist(now);
        }
        // Blitz's collapsed grid uses the first cell's raw widths even for a
        // computed style of 'none'. Normalize the used width only while all
        // four sides are invisible. The author's border styles stay live.
        for (id, marked) in &mut self.table_cells {
            let borderless = doc
                .get_node(*id)
                .and_then(|node| node.primary_styles())
                .is_some_and(|style| {
                    let border = style.get_border();
                    [
                        border.border_top_style,
                        border.border_right_style,
                        border.border_bottom_style,
                        border.border_left_style,
                    ]
                    .iter()
                    .all(|side| side.none_or_hidden())
                });
            if borderless != *marked {
                let name = QualName::new(None, ns!(), BORDERLESS.into());
                if borderless {
                    doc.mutate().set_attribute(*id, name, "");
                } else {
                    doc.mutate().clear_attribute(*id, name);
                }
                *marked = borderless;
            }
        }
        doc.resolve(now);
        position_inline_floats(doc);
    }
}

// In Blitz 4fccb38's inline line breaker, both place_floated_box's result
// and the stored box position are offset by the same padding + border.
// Correct the used position for painting and hit testing. The line breaker
// already excluded the right amount of space when laying out the surrounding text.
fn position_inline_floats(doc: &mut HtmlDocument) {
    let mut positions = Vec::new();
    for (_, parent) in doc.tree() {
        let Some(inline) = parent
            .element_data()
            .and_then(|el| el.inline_layout_data.as_ref())
        else {
            continue;
        };
        let parent_box = parent.unrounded_layout;
        let left = parent_box.padding.left + parent_box.border.left;
        let top = parent_box.padding.top + parent_box.border.top;
        if left == 0. && top == 0. {
            continue;
        }
        for inline_box in inline.layout.inline_boxes() {
            let id = inline_box.id as usize;
            let node = &doc.tree()[id];
            if node.style.float.is_floated()
                && node
                    .primary_styles()
                    .is_some_and(|style| !style.clone_position().is_absolutely_positioned())
            {
                let mut position = node.unrounded_layout.location;
                position.x = (position.x - left).round();
                position.y = (position.y - top).round();
                positions.push((id, position));
            }
        }
    }
    for (id, position) in positions {
        doc.get_node_mut(id)
            .expect("current inline box")
            .final_layout
            .location = position;
    }
}

#[cfg(test)]
#[path = "invoice_tests.rs"]
mod invoice_tests;

#[cfg(test)]
#[path = "table_alignment_tests.rs"]
mod table_alignment_tests;
