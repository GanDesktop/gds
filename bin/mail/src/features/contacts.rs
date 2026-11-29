//! Combine the local address book with this sender's acknowledged deliveries.
pub(crate) mod carddav;
use crate::{
    entities::{
        contacts::{Book, Catalogue, email_key, group_key},
        outbox::Store,
    },
    features::transport::Account,
    shared::data::data_dir,
};
use anyhow::Result;
use serde::Serialize;
use std::{
    collections::{HashMap, HashSet},
    ops::Range,
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Mailbox {
    pub name: String,
    pub email: String,
}
impl Mailbox {
    pub(crate) fn display(&self) -> String {
        if self.name.is_empty() {
            return self.email.clone();
        }
        let name = self.name.replace('\\', "\\\\").replace('"', "\\\"");
        format!("\"{name}\" <{}>", self.email)
    }
}
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub(crate) enum Candidate {
    Contact {
        mailbox: Mailbox,
    },
    Directory {
        mailbox: Mailbox,
        source: String,
    },
    Recent {
        mailbox: Mailbox,
    },
    Group {
        id: String,
        name: String,
        members: Vec<Mailbox>,
    },
}
impl Candidate {
    pub(crate) fn key(&self) -> String {
        match self {
            Self::Contact { mailbox }
            | Self::Recent { mailbox }
            | Self::Directory { mailbox, .. } => email_key(&mailbox.email),
            Self::Group { id, .. } => group_key(id),
        }
    }
    fn matches(&self, query: &str) -> Option<u8> {
        let (name, address) = match self {
            Self::Contact { mailbox }
            | Self::Recent { mailbox }
            | Self::Directory { mailbox, .. } => (mailbox.name.as_str(), mailbox.email.as_str()),
            Self::Group { name, .. } => (name.as_str(), ""),
        };
        let (name, address) = (name.to_lowercase(), address.to_lowercase());
        if name.starts_with(query) || address.starts_with(query) {
            Some(0)
        } else if name.contains(query) || address.contains(query) {
            Some(1)
        } else {
            None
        }
    }
}
#[derive(Clone, Default)]
pub(crate) struct Directory {
    pub catalogue: Catalogue,
    pub remote: Vec<(
        crate::entities::contacts::dav::Source,
        Vec<crate::entities::contacts::dav::Card>,
    )>,
    pub recent: Vec<String>,
    pub hidden: HashSet<String>,
}
impl Directory {
    pub(crate) fn group(&self, ids: &[String]) -> Vec<Mailbox> {
        let addresses: HashMap<_, _> = self
            .catalogue
            .people
            .iter()
            .flat_map(|person| {
                person.addresses.iter().map(move |a| {
                    (
                        a.id.as_str(),
                        Mailbox {
                            name: person.name.clone(),
                            email: a.email.clone(),
                        },
                    )
                })
            })
            .collect();
        let mut seen = HashSet::new();
        ids.iter()
            .filter_map(|id| addresses.get(id.as_str()))
            .filter(|m| seen.insert(email_key(&m.email)))
            .cloned()
            .collect()
    }
    pub(crate) fn suggest(&self, query: &str, limit: usize) -> Vec<Candidate> {
        let q = query.trim().to_lowercase();
        let mut results = Vec::new();
        let mut seen = HashSet::new();
        let mut add = |item: Candidate| {
            if let Some(rank) = item.matches(&q) {
                let key = item.key();
                if !self.hidden.contains(&key) && seen.insert(key) {
                    results.push((rank, item));
                }
            }
        };
        for p in &self.catalogue.people {
            for a in &p.addresses {
                add(Candidate::Contact {
                    mailbox: Mailbox {
                        name: p.name.clone(),
                        email: a.email.clone(),
                    },
                });
            }
        }
        for (book, cards) in &self.remote {
            for card in cards {
                if let Some(fields) = card.fields() {
                    for email in &fields.emails {
                        if let Ok(email) = crate::entities::identity::mailbox(email) {
                            add(Candidate::Directory {
                                mailbox: Mailbox {
                                    name: fields.name.clone(),
                                    email,
                                },
                                source: book.label.clone(),
                            });
                        }
                    }
                }
            }
        }
        for g in &self.catalogue.groups {
            if !g.members.is_empty() && g.name.to_lowercase().contains(&q) {
                add(Candidate::Group {
                    id: g.id.clone(),
                    name: g.name.clone(),
                    members: self.group(&g.members),
                });
            }
        }
        for email in &self.recent {
            add(Candidate::Recent {
                mailbox: Mailbox {
                    name: String::new(),
                    email: email.clone(),
                },
            });
        }
        results.sort_by_key(|(rank, _)| *rank);
        results
            .into_iter()
            .take(limit)
            .map(|(_, item)| item)
            .collect()
    }
}
pub(crate) fn scope(account: &Account) -> String {
    account
        .profile_key()
        .or_else(|_| account.sender_key())
        .unwrap_or_else(|_| "local".into())
}
pub(crate) fn book() -> Result<Book> {
    Book::open(&data_dir()?)
}
pub(crate) fn load(account: &Account) -> Result<Directory> {
    let data = data_dir()?;
    let db = Book::open(&data)?;
    let recent = if account.has_outgoing() {
        Store::open(&data, &account.sender_key()?)?.recent_recipients()?
    } else {
        vec![]
    };
    Ok(Directory {
        catalogue: db.catalogue()?,
        remote: db
            .dav_sources(&scope(account))?
            .into_iter()
            .map(|source| {
                let cards = db.dav_cards(&source.id)?;
                Ok((source, cards))
            })
            .collect::<Result<_>>()?,
        hidden: db.hidden(&scope(account))?,
        recent,
    })
}

/// Find just the address being edited, including quoted names containing commas.
pub(crate) fn token(value: &str, cursor: usize) -> Range<usize> {
    let cursor = value.floor_char_boundary(cursor.min(value.len()));
    let mut start = 0;
    let mut end = value.len();
    let (mut quote, mut escape, mut comment, mut angle) = (false, false, 0_u32, false);
    for (i, c) in value.char_indices() {
        if escape {
            escape = false;
            continue;
        }
        match c {
            '\\' if quote || comment > 0 => escape = true,
            '"' if comment == 0 => quote = !quote,
            '(' if !quote => comment += 1,
            ')' if !quote => comment = comment.saturating_sub(1),
            '<' if !quote && comment == 0 => angle = true,
            '>' if !quote && comment == 0 => angle = false,
            ',' if !quote && !angle && comment == 0 => {
                if i < cursor {
                    start = i + 1;
                } else {
                    end = i;
                    break;
                }
            }
            _ => {}
        }
    }
    let part = &value[start..end];
    start += part.len() - part.trim_start().len();
    start..end
}
pub(crate) fn insert(value: &str, range: &Range<usize>, members: &[Mailbox]) -> (String, usize) {
    let joined = members
        .iter()
        .map(Mailbox::display)
        .collect::<Vec<_>>()
        .join(", ");
    let mut result = value.to_owned();
    result.replace_range(range.clone(), &joined);
    (result, range.start + joined.len())
}

#[cfg(test)]
mod tests;
