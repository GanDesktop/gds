//! Resolve mail table, presentational attributes, and float layout in the embedded Blitz reader.
use blitz_dom::{QualName, local_name, ns};
use blitz_html::HtmlDocument;
use std::collections::BTreeSet;

const UNCOLLAPSE: &str = "data-gds-uncollapse";
const FIXED_COLS: &str = "data-gds-fixed-cols";

pub(super) struct MailLayout {
    tables: Vec<(usize, bool, bool)>,
}

fn parse_px_attr(raw: &str) -> Option<(String, u32)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 8 {
        return None;
    }
    let digits = trimmed
        .strip_suffix("px")
        .or_else(|| trimmed.strip_suffix("PX"))
        .unwrap_or(trimmed);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let px = digits.parse::<u32>().ok()?.min(2000);
    // Only echo strictly safe attribute values back into UA CSS selectors.
    if trimmed.bytes().all(|b| b.is_ascii_alphanumeric()) {
        Some((trimmed.to_owned(), px))
    } else {
        None
    }
}

fn collect_px_attrs(doc: &HtmlDocument, selector: &str, attr: &str) -> BTreeSet<(String, u32)> {
    let mut values = BTreeSet::new();
    let Ok(ids) = doc.query_selector_all(selector) else {
        return values;
    };
    for id in ids {
        if let Some(raw) = doc
            .get_node(id)
            .and_then(|node| node.element_data())
            .and_then(|el| el.attrs.iter().find(|a| a.name.local.as_ref() == attr))
            .map(|a| a.value.as_str())
            && let Some(parsed) = parse_px_attr(raw)
        {
            values.insert(parsed);
        }
    }
    values
}

fn first_row_all_percent_columns(doc: &HtmlDocument, table_id: usize) -> bool {
    let Some(table) = doc.get_node(table_id) else {
        return false;
    };
    let mut stack: Vec<usize> = table.children.iter().rev().copied().collect();
    let mut first_row = None;
    while let Some(id) = stack.pop() {
        let Some(node) = doc.get_node(id) else {
            continue;
        };
        let Some(el) = node.element_data() else {
            continue;
        };
        if el.name.local == local_name!("tr") {
            first_row = Some(id);
            break;
        }
        if matches!(
            el.name.local,
            local_name!("tbody") | local_name!("thead") | local_name!("tfoot")
        ) {
            stack.extend(node.children.iter().rev().copied());
        }
    }
    let Some(row_id) = first_row else {
        return false;
    };
    let Some(row) = doc.get_node(row_id) else {
        return false;
    };
    let mut count = 0usize;
    let mut total_pct = 0.0f32;
    for &cell_id in &row.children {
        let Some(cell) = doc.get_node(cell_id) else {
            continue;
        };
        let Some(el) = cell.element_data() else {
            continue;
        };
        if !matches!(el.name.local, local_name!("td") | local_name!("th")) {
            continue;
        }
        if el
            .attr(local_name!("colspan"))
            .and_then(|v| v.parse::<u16>().ok())
            .is_some_and(|span| span > 1)
        {
            return false;
        }
        let Some(styles) = cell.primary_styles() else {
            return false;
        };
        let width_dbg = format!("{:?}", styles.get_position().width);
        let Some(pct_part) = width_dbg
            .split("Percentage(")
            .last()
            .and_then(|s| s.split(')').next())
        else {
            return false;
        };
        let Ok(pct) = pct_part.parse::<f32>() else {
            return false;
        };
        if pct <= 0.0 {
            return false;
        }
        count += 1;
        total_pct += pct;
    }
    count >= 2 && total_pct <= 1.05
}

impl MailLayout {
    pub(super) fn new(doc: &mut HtmlDocument) -> Self {
        let tables = doc
            .query_selector_all("table")
            .expect("static table selector");

        // Blitz's collapsed table border painter uses only the first cell's top border width/color
        // across all 4 outer sides and every internal gutter (even when border-style is 'none')
        // while zeroing out per-cell borders. Converting collapsed tables to `separate` with
        // `border-spacing: 0` eliminates stray black grids and restores accurate per-cell borders
        // and border-radius. Also provide standard HTML email presentational hints that Blitz omits.
        let mut ua = format!(
            r#"table[{UNCOLLAPSE}] {{ border-collapse: separate !important; border-spacing: 0 !important }}
               table[{FIXED_COLS}] {{ table-layout: fixed !important }}
               img:not([src]) {{ display: none !important }}
               table[align="center" i] {{ margin-inline: auto }}
               table[align="left" i] {{ float: left }}
               table[align="right" i] {{ float: right }}
               td[align="center" i] > table:not([align]), th[align="center" i] > table:not([align]) {{ margin-inline: auto }}
               center {{ display: block; text-align: center }}
               center > table:not([align]) {{ margin-inline: auto }}
               td[nowrap], th[nowrap] {{ white-space: nowrap }}
               font[size="1"] {{ font-size: 10px }}
               font[size="2"] {{ font-size: 13px }}
               font[size="3"] {{ font-size: 16px }}
               font[size="4"] {{ font-size: 18px }}
               font[size="5"] {{ font-size: 24px }}
               font[size="6"] {{ font-size: 32px }}
               font[size="7"] {{ font-size: 48px }}"#
        );

        for (raw, px) in collect_px_attrs(doc, "table[cellspacing]", "cellspacing") {
            ua.push_str(&format!(
                "\ntable[cellspacing=\"{raw}\"] {{ border-spacing: {px}px }}"
            ));
        }
        for (raw, px) in collect_px_attrs(doc, "table[cellpadding]", "cellpadding") {
            ua.push_str(&format!(
                "\ntable[cellpadding=\"{raw}\"] > tr > td, \
                 table[cellpadding=\"{raw}\"] > tr > th, \
                 table[cellpadding=\"{raw}\"] > tbody > tr > td, \
                 table[cellpadding=\"{raw}\"] > tbody > tr > th, \
                 table[cellpadding=\"{raw}\"] > thead > tr > td, \
                 table[cellpadding=\"{raw}\"] > thead > tr > th, \
                 table[cellpadding=\"{raw}\"] > tfoot > tr > td, \
                 table[cellpadding=\"{raw}\"] > tfoot > tr > th {{ padding: {px}px }}"
            ));
        }
        for (raw, px) in collect_px_attrs(doc, "td[height], th[height]", "height") {
            ua.push_str(&format!(
                "\ntd[height=\"{raw}\"], th[height=\"{raw}\"] {{ height: {px}px }}"
            ));
        }
        for (raw, px) in collect_px_attrs(doc, "tr[height]", "height") {
            ua.push_str(&format!(
                "\ntr[height=\"{raw}\"] > td, tr[height=\"{raw}\"] > th {{ height: {px}px }}"
            ));
        }

        doc.add_user_agent_stylesheet(&ua);
        Self {
            tables: tables.into_iter().map(|id| (id, false, false)).collect(),
        }
    }

    pub(super) fn resolve(&mut self, doc: &mut HtmlDocument, now: f64) {
        if !self.tables.is_empty() {
            doc.resolve_stylist(now);
        }
        for (id, uncollapsed, fixed_cols) in &mut self.tables {
            if !*uncollapsed {
                let collapsed = doc
                    .get_node(*id)
                    .and_then(|node| node.primary_styles())
                    .is_some_and(|style| {
                        format!("{:?}", style.clone_border_collapse()) == "Collapse"
                    });
                if collapsed {
                    let name = QualName::new(None, ns!(), UNCOLLAPSE.into());
                    doc.mutate().set_attribute(*id, name, "");
                    *uncollapsed = true;
                }
            }
            if !*fixed_cols {
                let should_fix = doc
                    .get_node(*id)
                    .and_then(|node| node.primary_styles())
                    .is_some_and(|style| {
                        format!("{:?}", style.clone_table_layout()) == "Auto"
                            && format!("{:?}", style.get_position().width) != "Auto"
                    })
                    && first_row_all_percent_columns(doc, *id);
                if should_fix {
                    let name = QualName::new(None, ns!(), FIXED_COLS.into());
                    doc.mutate().set_attribute(*id, name, "");
                    *fixed_cols = true;
                }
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
