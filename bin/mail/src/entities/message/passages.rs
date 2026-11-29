//! Reading order for the native keyboard reader, projected from the same parsed MIME body.
use super::{Group, Message, Node};
use url::Url;

#[derive(Clone, Copy, Default, Eq, PartialEq)]
pub(crate) enum Kind {
    #[default]
    Text,
    Heading,
    Code,
    ListItem,
    Image,
    TableHeader,
}

pub(crate) struct Passage {
    pub text: String,
    pub kind: Kind,
    pub quoted: bool,
    pub link: Option<Url>,
}

#[derive(Clone, Copy, Default)]
struct Context {
    kind: Kind,
    quoted: bool,
}

#[derive(Default)]
struct Reader {
    text: String,
    rows: Vec<Passage>,
}

impl Reader {
    fn flush(&mut self, context: Context, link: Option<&Url>) {
        let raw = std::mem::take(&mut self.text);
        let mut text = if context.kind == Kind::Code {
            raw
        } else {
            raw.split_whitespace().collect::<Vec<_>>().join(" ")
        };
        if text.is_empty() {
            let Some(url) = link else { return };
            text = url.to_string();
        }
        self.rows.push(Passage {
            text,
            kind: context.kind,
            quoted: context.quoted,
            link: link.cloned(),
        });
    }

    fn visit(&mut self, nodes: &[Node], context: Context) {
        for node in nodes {
            match node {
                Node::Text(text) => self.text.push_str(text),
                Node::Break => self.flush(context, None),
                Node::Group(Group::Inline, _, children) => self.visit(children, context),
                Node::Group(group, _, children) => {
                    self.flush(context, None);
                    let inner = Context {
                        kind: match group {
                            Group::Heading => Kind::Heading,
                            Group::Pre => Kind::Code,
                            Group::ListItem => Kind::ListItem,
                            _ => context.kind,
                        },
                        quoted: context.quoted || *group == Group::Quote,
                    };
                    self.visit(children, inner);
                    self.flush(inner, None);
                }
                Node::Link(url, children) => {
                    self.flush(context, None);
                    super::html::caption(children, &mut self.text);
                    self.flush(context, Some(url));
                }
                Node::Image { alt, .. } => {
                    self.flush(context, None);
                    self.text.push_str(alt);
                    self.flush(
                        Context {
                            kind: Kind::Image,
                            ..context
                        },
                        None,
                    );
                }
                Node::Table { cells, .. } => {
                    self.flush(context, None);
                    for cell in cells {
                        let inner = Context {
                            kind: if cell.header {
                                Kind::TableHeader
                            } else {
                                context.kind
                            },
                            ..context
                        };
                        self.visit(&cell.nodes, inner);
                        self.flush(inner, None);
                    }
                }
            }
        }
    }
}

impl Message {
    pub(crate) fn passages(&self) -> Vec<Passage> {
        let mut reader = Reader::default();
        if let Some(document) = &self.html {
            reader.visit(&document.0, Context::default());
            reader.flush(Context::default(), None);
        }
        if reader.rows.is_empty() {
            for line in self.text.lines().filter(|s| !s.trim().is_empty()) {
                reader.rows.push(Passage {
                    text: line.to_owned(),
                    kind: Kind::Text,
                    quoted: line.trim_start().starts_with('>'),
                    link: None,
                });
            }
        }
        reader.rows
    }
}

#[cfg(test)]
mod tests;
