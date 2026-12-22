//! Safe GitHub-Flavored Markdown renderer with native text selection, clickable links,
//! copyable fenced code blocks, task lists, and tables (modeled after GPUI Kit `TextView`).

use markdown::{
    ParseOptions,
    mdast::{AlignKind, Node},
};
use zgui::prelude::*;
use zgui::reactive::{LocalStorage, Signal, UnsyncCallback};
use zgui::view::{AttrName, current_host};
use zgui::vocab::{Key, NamedKey, Role};
use zgui::{component, include_css, view};

use crate::app::Gds;
use crate::ui::controls::button::ButtonSize;
use crate::ui::controls::clipboard::CopyButtonProps;
use crate::ui::primitives::icon::{IconName, IconProps};
use crate::ui::primitives::selectable_text::SelectableTextProps;
use crate::ui::primitives::separator::SeparatorProps;
use crate::ui::support::i18n_text_or;

const MARKDOWN_SHEET: &str = "gds-ui-markdown";
const MARKDOWN_CSS: &str = include_css!("markdown.css");

fn install_markdown_stylesheet() {
    crate::ui::styles::install_ui_stylesheets();
    if current_host().is_some() {
        zgui::view::install_stylesheet(MARKDOWN_SHEET, MARKDOWN_CSS);
    }
}

/// Returns `true` only for safe, externally openable URI schemes (`http:`, `https:`, `mailto:`).
///
/// Rejects `javascript:`, `file:`, `data:`, and relative/malformed paths so untrusted meeting
/// notes or message bodies never trigger local file launches or script schemes.
#[must_use]
pub fn is_safe_markdown_url(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://") || lower.starts_with("mailto:")
}

/// Extracts plain text from an MDAST node subtree (used for link accessible labels & image alt).
fn plain_text_of(node: &Node, out: &mut String) {
    match node {
        Node::Text(n) => out.push_str(&n.value),
        Node::InlineCode(n) => out.push_str(&n.value),
        Node::Code(n) => out.push_str(&n.value),
        Node::Image(n) => out.push_str(&n.alt),
        Node::Break(_) => out.push(' '),
        _ => {
            if let Some(children) = node.children() {
                for child in children {
                    plain_text_of(child, out);
                }
            }
        }
    }
}

fn open_markdown_url(url: &str, on_link: Option<UnsyncCallback<String>>) {
    if !is_safe_markdown_url(url) {
        return;
    }
    if let Some(cb) = on_link {
        cb.run(url.to_owned());
    } else if let Some(gds) = Gds::try_current() {
        gds.ui().open_url(url);
    }
}

fn render_inline(node: &Node, on_link: Option<UnsyncCallback<String>>) -> AnyView {
    match node {
        Node::Text(n) => AnyView::new(view! {
            text(class = "gds-md__run") {{n.value.clone()}}
        }),
        Node::Strong(n) => {
            let children: Vec<AnyView> = n
                .children
                .iter()
                .map(|c| render_inline(c, on_link))
                .collect();
            AnyView::new(view! {
                box(class = "gds-md__strong") { {children} }
            })
        }
        Node::Emphasis(n) => {
            let children: Vec<AnyView> = n
                .children
                .iter()
                .map(|c| render_inline(c, on_link))
                .collect();
            AnyView::new(view! {
                box(class = "gds-md__em") { {children} }
            })
        }
        Node::Delete(n) => {
            let children: Vec<AnyView> = n
                .children
                .iter()
                .map(|c| render_inline(c, on_link))
                .collect();
            AnyView::new(view! {
                box(class = "gds-md__del") { {children} }
            })
        }
        Node::InlineCode(n) => AnyView::new(view! {
            text(class = "gds-md__inline-code") {{n.value.clone()}}
        }),
        Node::Break(_) => AnyView::new(view! {
            text(class = "gds-md__run") {{"\n"}}
        }),
        Node::Link(n) => {
            let mut label = String::new();
            for c in &n.children {
                plain_text_of(c, &mut label);
            }
            if label.is_empty() {
                label.clone_from(&n.url);
            }
            if !is_safe_markdown_url(&n.url) {
                return AnyView::new(view! {
                    text(class = "gds-md__run") {{label}}
                });
            }
            let href_click = n.url.clone();
            let href_key = n.url.clone();
            let href_desc = n.url.clone();
            AnyView::new(view! {
                control(
                    class = "gds-md__link",
                    tabindex = Focus::Sequential,
                    a11y:role = Role::Link,
                    a11y:label = label.clone(),
                    a11y:description = href_desc,
                    on:click = move |ev: &mut EventCx<'_, events::Click>| {
                        ev.stop_propagation();
                        open_markdown_url(&href_click, on_link);
                    },
                    on:key_down = move |ev: &mut EventCx<'_, events::KeyDown>| {
                        if matches!(ev.key, Key::Named(NamedKey::Enter | NamedKey::Space)) {
                            ev.prevent_default();
                            ev.stop_propagation();
                            open_markdown_url(&href_key, on_link);
                        }
                    },
                ) {
                    text(class = "gds-md__link-text") {{label}}
                }
            })
        }
        Node::Image(n) => {
            let fallback = if n.alt.trim().is_empty() {
                n.url.clone()
            } else {
                format!("[{}]", n.alt)
            };
            AnyView::new(view! {
                text(class = "gds-md__muted") {{fallback}}
            })
        }
        Node::Html(n) => AnyView::new(view! {
            text(class = "gds-md__inline-code") {{n.value.clone()}}
        }),
        _ => {
            let mut text_buf = String::new();
            plain_text_of(node, &mut text_buf);
            if text_buf.is_empty() {
                AnyView::new(())
            } else {
                AnyView::new(view! {
                    text(class = "gds-md__run") {{text_buf}}
                })
            }
        }
    }
}

fn render_inline_slice(nodes: &[Node], on_link: Option<UnsyncCallback<String>>) -> Vec<AnyView> {
    nodes
        .iter()
        .map(|node| render_inline(node, on_link))
        .collect()
}

fn align_str(align: AlignKind) -> &'static str {
    match align {
        AlignKind::Center => "center",
        AlignKind::Right => "right",
        AlignKind::Left | AlignKind::None => "left",
    }
}

fn render_block(node: &Node, on_link: Option<UnsyncCallback<String>>) -> AnyView {
    match node {
        Node::Heading(h) => {
            let level = usize::from(h.depth.clamp(1, 6));
            let level_attr = level.to_string();
            let inlines = render_inline_slice(&h.children, on_link);
            AnyView::new(view! {
                box(
                    class = "gds-md__heading",
                    attr:data-level = level_attr,
                    a11y:role = Role::Heading,
                    a11y:level = level,
                ) {
                    {inlines}
                }
            })
        }
        Node::Paragraph(p) => {
            let inlines = render_inline_slice(&p.children, on_link);
            AnyView::new(view! {
                box(class = "gds-md__p") { {inlines} }
            })
        }
        Node::Code(code) => {
            let lang = code
                .lang
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("text")
                .to_owned();
            let source = code.value.clone();
            let copy_val = Signal::stored_local(source.clone());
            let copy_tip = Signal::derive_local(|| i18n_text_or("markdown-copy-code", "Copy code"));
            AnyView::new(view! {
                column(class = "gds-md__code-block") {
                    row(class = "gds-md__code-head") {
                        text(class = "gds-md__code-lang") {{lang}}
                        CopyButton(
                            value = copy_val,
                            tooltip = copy_tip,
                            size = ButtonSize::IconXs,
                        )
                    }
                    scroll(class = "gds-md__code-scroll") {
                        SelectableText(mono = true, wrap = false, class = "gds-md__code-body") {
                            {source}
                        }
                    }
                }
            })
        }
        Node::Blockquote(bq) => {
            let blocks: Vec<AnyView> = bq
                .children
                .iter()
                .map(|c| render_block(c, on_link))
                .collect();
            AnyView::new(view! {
                column(class = "gds-md__quote") { {blocks} }
            })
        }
        Node::List(list) => {
            let start = list.start.unwrap_or(1);
            let ordered = list.ordered;
            let items: Vec<AnyView> = list
                .children
                .iter()
                .enumerate()
                .map(|(idx, child)| render_list_item(child, ordered, start + idx as u32, on_link))
                .collect();
            AnyView::new(view! {
                column(class = "gds-md__list") { {items} }
            })
        }
        Node::ThematicBreak(_) => AnyView::new(view! {
            Separator(class = "gds-md__hr")
        }),
        Node::Table(table) => render_table(&table.align, &table.children, on_link),
        Node::Html(html) => {
            let escaped = html.value.clone();
            AnyView::new(view! {
                SelectableText(mono = true, muted = true, class = "gds-md__p") {{escaped}}
            })
        }
        _ => {
            if let Some(children) = node.children() {
                let blocks: Vec<AnyView> =
                    children.iter().map(|c| render_block(c, on_link)).collect();
                AnyView::new(view! {
                    column(class = "gds-md__group") { {blocks} }
                })
            } else {
                AnyView::new(())
            }
        }
    }
}

fn render_list_item(
    node: &Node,
    ordered: bool,
    ordinal: u32,
    on_link: Option<UnsyncCallback<String>>,
) -> AnyView {
    let Node::ListItem(item) = node else {
        return render_block(node, on_link);
    };
    let marker = if let Some(checked) = item.checked {
        let icon = if checked {
            IconName::CircleCheck
        } else {
            IconName::Circle
        };
        let state_attr = checked.then(|| "true".to_owned());
        AnyView::new(view! {
            box(class = "gds-md__task-marker", attr:data-checked = state_attr, a11y:hidden = true) {
                Icon(name = icon, size = 14.0)
            }
        })
    } else if ordered {
        AnyView::new(view! {
            text(class = "gds-md__list-marker gds-md__list-marker--ordered", a11y:hidden = true) {
                {format!("{ordinal}.")}
            }
        })
    } else {
        AnyView::new(view! {
            text(class = "gds-md__list-marker", a11y:hidden = true) {{"•"}}
        })
    };

    let body: Vec<AnyView> = item
        .children
        .iter()
        .map(|c| render_block(c, on_link))
        .collect();
    AnyView::new(view! {
        row(class = "gds-md__list-item") {
            {marker}
            column(class = "gds-md__list-body") { {body} }
        }
    })
}

fn render_table(
    align: &[AlignKind],
    rows: &[Node],
    on_link: Option<UnsyncCallback<String>>,
) -> AnyView {
    let rendered_rows: Vec<AnyView> = rows
        .iter()
        .enumerate()
        .filter_map(|(row_idx, row_node)| {
            let Node::TableRow(tr) = row_node else {
                return None;
            };
            let is_header = row_idx == 0;
            let cells: Vec<AnyView> = tr
                .children
                .iter()
                .enumerate()
                .map(|(col_idx, cell_node)| {
                    let col_align = align.get(col_idx).copied().unwrap_or(AlignKind::None);
                    let inlines = cell_node
                        .children()
                        .map(|c| render_inline_slice(c, on_link))
                        .unwrap_or_default();
                    let cell_class = if is_header {
                        "gds-md__table-cell gds-md__table-cell--head"
                    } else {
                        "gds-md__table-cell"
                    };
                    AnyView::new(view! {
                        box(class = cell_class, attr:data-align = align_str(col_align)) {
                            {inlines}
                        }
                    })
                })
                .collect();
            let row_class = if is_header {
                "gds-md__table-row gds-md__table-row--head"
            } else {
                "gds-md__table-row"
            };
            Some(AnyView::new(view! {
                row(class = row_class) { {cells} }
            }))
        })
        .collect();

    AnyView::new(view! {
        column(class = "gds-md__table") { {rendered_rows} }
    })
}

/// Parses GitHub-Flavored Markdown into an MDAST root node, falling back to plain text on error.
#[must_use]
pub fn parse_gfm_blocks(source: &str) -> Vec<Node> {
    match markdown::to_mdast(source, &ParseOptions::gfm()) {
        Ok(Node::Root(root)) => root.children,
        Ok(other) => vec![other],
        Err(_) => Vec::new(),
    }
}

/// Renders GitHub-Flavored Markdown with native text selection, copyable code blocks, task lists,
/// tables, and validated links (`http://`, `https://`, `mailto:`).
#[component]
pub fn MarkdownView(
    #[prop(into)] source: Signal<String, LocalStorage>,
    #[prop(default = false)] compact: bool,
    #[prop(optional)] on_link: Option<UnsyncCallback<String>>,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
) -> impl IntoView {
    install_markdown_stylesheet();
    let own = Attrs::new().attribute(
        AttrName::new("data-compact"),
        compact.then(|| "true".to_owned()),
    );

    view! {
        column(class = "gds-md", {..own}, class = class, {..attrs}) {
            {move || {
                let raw = source.get();
                let blocks = parse_gfm_blocks(&raw);
                if blocks.is_empty() && !raw.trim().is_empty() {
                    return vec![AnyView::new(view! {
                        SelectableText {{raw}}
                    })];
                }
                blocks
                    .iter()
                    .map(|node| render_block(node, on_link))
                    .collect::<Vec<_>>()
            }}
        }
    }
}

#[cfg(test)]
mod tests {
    use markdown::mdast::Node;

    use super::{is_safe_markdown_url, parse_gfm_blocks};

    #[test]
    fn url_sanitizer_permits_only_web_and_mailto_schemes() {
        assert!(is_safe_markdown_url("https://example.org/docs?a=1#top"));
        assert!(is_safe_markdown_url("HTTP://EXAMPLE.ORG"));
        assert!(is_safe_markdown_url("mailto:atlas@gds.dev"));

        for blocked in [
            "",
            "   ",
            "javascript:alert(1)",
            "file:///etc/passwd",
            "data:text/html,<h1>x</h1>",
            "/relative/path",
            "https://bad\nnewline.example",
        ] {
            assert!(
                !is_safe_markdown_url(blocked),
                "unsafe url {blocked:?} should be rejected"
            );
        }
    }

    #[test]
    fn parse_gfm_blocks_handles_headings_lists_code_and_tables() {
        let doc = "# Title\n\nHello **world** with `code`.\n\n- [x] Done\n- [ ] Todo\n\n```rust\nfn main() {}\n```\n\n| A | B |\n|---|---:|\n| 1 | 2 |\n";
        let blocks = parse_gfm_blocks(doc);
        assert!(blocks.iter().any(|n| matches!(n, Node::Heading(_))));
        assert!(blocks.iter().any(|n| matches!(n, Node::Paragraph(_))));
        assert!(blocks.iter().any(|n| matches!(n, Node::List(_))));
        assert!(blocks.iter().any(|n| matches!(n, Node::Code(_))));
        assert!(blocks.iter().any(|n| matches!(n, Node::Table(_))));
    }
}
