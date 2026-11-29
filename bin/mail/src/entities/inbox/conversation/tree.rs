use super::{Document, Row};
use std::collections::{HashMap, HashSet};

pub(super) fn ordered(
    mut docs: HashMap<String, Document>,
    fallback: HashMap<String, String>,
    baseline: i64,
) -> Vec<Row> {
    let mut ids: Vec<_> = docs.keys().cloned().collect();
    ids.sort_by(|a, b| {
        (docs[a].sent.unwrap_or(i64::MAX), a).cmp(&(docs[b].sent.unwrap_or(i64::MAX), b))
    });
    let mut children: HashMap<String, Vec<String>> = HashMap::new();
    let mut roots = Vec::new();
    let mut missing = HashSet::new();
    for id in &ids {
        let mut p = docs[id].parent.as_ref().or_else(|| fallback.get(id));
        let mut skipped = HashSet::new();
        while let Some(parent) = p {
            if parent == id || !skipped.insert(parent) {
                p = None;
                break;
            }
            if docs.contains_key(parent) {
                break;
            }
            missing.insert(id.clone());
            p = fallback.get(parent);
        }
        if let Some(parent) = p {
            children.entry(parent.clone()).or_default().push(id.clone());
        } else {
            roots.push(id.clone());
        }
    }
    let mut out = Vec::with_capacity(ids.len());
    // A malformed cycle has no root. Visit any remaining row once in date order.
    for root in roots.iter().chain(&ids) {
        if !docs.contains_key(root) {
            continue;
        }
        let mut stack = vec![(root.clone(), 0)];
        while let Some((id, depth)) = stack.pop() {
            let Some(mut d) = docs.remove(&id) else {
                continue;
            };
            d.copies.sort_by(|a, b| {
                (!a.folder.eq_ignore_ascii_case("INBOX"), &a.folder, a.uid).cmp(&(
                    !b.folder.eq_ignore_ascii_case("INBOX"),
                    &b.folder,
                    b.uid,
                ))
            });
            out.push(Row {
                token: d.node,
                depth,
                children: false,
                sender: d.sender,
                subject: d.subject,
                copies: d.copies,
                unread: d.unread,
                new: d.arrival > baseline,
                missing_parent: missing.contains(&id),
            });
            if let Some(next) = children.get(&id) {
                stack.extend(next.iter().rev().map(|n| (n.clone(), depth + 1)));
            }
        }
    }
    for i in 1..out.len() {
        if out[i].depth > out[i - 1].depth {
            out[i - 1].children = true;
        }
    }
    out
}
