use super::Marks;
use crate::entities::message::{
    Message,
    passages::{Kind, Passage},
};
use gds::i18n::text_untracked as text;
use std::rc::Rc;
use zgui::{
    prelude::*,
    reactive::{RenderEffect, UnsyncCallback, on_cleanup_local},
};

fn label(passage: &Passage) -> String {
    let name = if passage.quoted {
        gds::t_untracked!("mail-read-quotation", content = passage.text.as_str())
    } else {
        passage.text.clone()
    };
    match &passage.link {
        Some(url) if name != url.as_str() => {
            gds::t_untracked!(
                "mail-read-destination",
                name = name.as_str(),
                destination = url.as_str()
            )
        }
        _ => name,
    }
}

pub(crate) fn read_passages(
    message: &Message,
    marks: &Marks,
    request_focus: RwSignal<bool>,
    open: impl Fn(&str) + Copy + 'static,
) -> AnyView {
    let passages = message.passages();
    let labels: Vec<_> = passages.iter().map(label).collect();
    marks.index_passages(labels.iter().map(String::as_str));
    let nodes: Rc<[NodeRef]> = (0..passages.len()).map(|_| NodeRef::new()).collect();
    let current = RwSignal::new(0usize);
    let first = nodes.first().copied().unwrap_or_default();
    let first_size = first.observe_border_size();
    let focus = RenderEffect::new(move |_| {
        if request_focus.get() && first_size.get().is_some_and(|b| b.height.0 > 0.) {
            first.focus();
            first.scroll_to(ScrollTarget::IntoView, ScrollBehavior::Instant);
            request_focus.set(false);
        }
    });
    on_cleanup_local(move || drop(focus));
    let empty = passages.is_empty();
    let rows = passages
        .into_iter()
        .zip(labels)
        .enumerate()
        .map(|(index, (passage, label))| {
            let nodes = Rc::clone(&nodes);
            let node = nodes[index];
            let activate = passage
                .link
                .map(|url| UnsyncCallback::new(move |()| open(url.as_str())));
            let heading = matches!(passage.kind, Kind::Heading | Kind::TableHeader);
            let start = marks.position();
            let content = marks.run(&label);
            let anchor = marks.anchor(start);
            // Orca obtains text from the focused list item's accessible name.
            // A semantic heading on this wrapper would require an AT-SPI Text interface.
            let role = if activate.is_some() {
                Role::Link
            } else {
                Role::ListItem
            };
            AnyView::new(view! {
                box(node_ref=node, class="mail-passage",
                    class:mail-heading=heading, class:mail-code=passage.kind==Kind::Code,
                    class:mail-passage-link=activate.is_some(), class:mail-quote=passage.quoted,
                    attr:tabindex=move ||Some(if current.get()==index {"0"} else {"-1"}.to_owned()),
                    a11y:role=role, a11y:label=label,
                    on:focus_in=move |_| current.set(index),
                    on:click=move |_| {
                        node.focus();
                        if let Some(action) = activate { action.run(()); }
                    },
                    on:key_down=move |event:&mut EventCx<'_,events::KeyDown>| {
                        if !event.modifiers.is_empty() { return; }
                        let next = match event.key {
                            Key::Named(NamedKey::ArrowDown) => (index+1).min(nodes.len()-1),
                            Key::Named(NamedKey::ArrowUp) => index.saturating_sub(1),
                            Key::Named(NamedKey::Home) => 0,
                            Key::Named(NamedKey::End) => nodes.len()-1,
                            Key::Named(NamedKey::Enter) if activate.is_some() => {
                                event.prevent_default();
                                event.stop_propagation();
                                if let Some(action) = activate { action.run(()); }
                                return;
                            }
                            _ => return,
                        };
                        event.prevent_default();
                        event.stop_propagation();
                        nodes[next].focus();
                        nodes[next].scroll_to(ScrollTarget::IntoView, ScrollBehavior::Instant);
                    }) {{anchor}{content}}
            })
        })
        .collect::<Vec<_>>();
    AnyView::new(view! {
        column(class="mail-body", a11y:role=Role::Group, a11y:label=text("mail-read-passages")) {
            text(class="mail-status") {{text("mail-read-keys")}}
            {rows}
            {empty.then(||view!{
                text(node_ref=first, tabindex=Focus::Sequential, a11y:label=text("mail-read-empty")) {
                    {text("mail-read-empty")}
                }
            })}
        }
    })
}
