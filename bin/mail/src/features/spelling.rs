//! Review draft prose against installed Enchant dictionaries in a background task.
mod scan;
use crate::{
    entities::spelling::{Dictionary, Settings, Word},
    shared::data::data_dir,
};
use anyhow::{Context, Result, ensure};
use std::{
    collections::HashSet,
    env,
    io::{ErrorKind, Write},
    ops::Range,
    process::{Command, Stdio},
};

#[derive(Clone)]
pub(crate) struct Miss {
    pub word: String,
    pub range: Range<usize>,
    pub suggestions: Vec<String>,
}
pub(crate) struct Review {
    pub body: String,
    pub settings: Settings,
    pub languages: Vec<String>,
    pub words: Vec<Word>,
    pub issues: Vec<Miss>,
}
impl Review {
    pub fn context(&self, issue: &Miss) -> String {
        let range = &issue.range;
        let start = self.body[..range.start]
            .char_indices()
            .rev()
            .nth(30)
            .map_or(0, |(i, _)| i);
        let end = self.body[range.end..]
            .char_indices()
            .nth(30)
            .map_or(self.body.len(), |(i, _)| range.end + i);
        self.body[start..end].to_owned()
    }

    pub fn replacement_range(&self, current: &str, issue: &Miss) -> Option<Range<usize>> {
        (current == self.body && current.get(issue.range.clone()) == Some(issue.word.as_str()))
            .then(|| issue.range.clone())
    }
}

pub(crate) enum Action {
    Read,
    Configure(Settings),
    Remember(String, Word),
    Forget(String, String),
}

fn languages() -> Result<Vec<String>> {
    let run = match Command::new("enchant-lsmod-2").arg("-list-dicts").output() {
        Ok(v) => v,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(e.into()),
    };
    ensure!(run.status.success(), "Cannot list system dictionaries");
    let mut list: Vec<String> = std::str::from_utf8(&run.stdout)?
        .lines()
        .filter_map(|l| l.split_whitespace().next())
        .filter(|s| {
            s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '@' | '.'))
        })
        .map(str::to_owned)
        .collect();
    list.sort();
    list.dedup();
    Ok(list)
}

fn default_language(langs: &[String]) -> String {
    let locale = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .find_map(|v| env::var(v).ok().filter(|s| !s.is_empty()))
        .unwrap_or_default();
    let locale = locale
        .split('.')
        .next()
        .unwrap_or_default()
        .replace('-', "_");
    let family = locale.split('_').next().unwrap_or_default();
    langs
        .iter()
        .find(|l| *l == &locale)
        .or_else(|| langs.iter().find(|l| l.split('_').next() == Some(family)))
        .or_else(|| langs.iter().find(|l| *l == "en_US"))
        .or(langs.first())
        .cloned()
        .unwrap_or_default()
}

pub(crate) fn review(body: String, action: Action) -> Result<Review> {
    let db = Dictionary::open(&data_dir()?)?;
    match action {
        Action::Read => {}
        Action::Configure(s) => db.configure(&s)?,
        Action::Remember(language, word) => db.remember(&language, &word)?,
        Action::Forget(language, word) => db.forget(&language, &word)?,
    }
    let mut settings = db.settings()?;
    let languages = languages()?;
    if settings.language.is_empty() {
        settings.language = default_language(&languages);
    }
    let words = db.words(&settings.language)?;
    let issues = if languages.contains(&settings.language) {
        check(&body, &settings, &words)?
    } else {
        vec![]
    };
    Ok(Review {
        body,
        settings,
        languages,
        words,
        issues,
    })
}

fn check(body: &str, settings: &Settings, words: &[Word]) -> Result<Vec<Miss>> {
    let ranges = scan::prose(body, settings);
    if ranges.is_empty() {
        return Ok(vec![]);
    }
    let mut child = Command::new("enchant-2")
        .args(["-a", "-d", &settings.language])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("Cannot start the local spelling engine")?;
    let mut stdin = child
        .stdin
        .take()
        .context("Spelling input is unavailable")?;
    let output = std::thread::scope(|scope| -> Result<_> {
        let writer = scope.spawn(|| -> std::io::Result<()> {
            for span in &ranges {
                writeln!(stdin, "^{}", &body[span.clone()])?;
            }
            drop(stdin);
            Ok(())
        });
        let output = child.wait_with_output()?;
        writer
            .join()
            .map_err(|_| anyhow::anyhow!("Spelling input stopped"))??;
        Ok(output)
    })?;
    ensure!(
        output.status.success(),
        "The selected dictionary could not complete this check"
    );
    let reply = std::str::from_utf8(&output.stdout)?;
    let (_, records) = reply.split_once('\n').context("Missing Enchant response")?;
    let mut groups = records.split("\n\n");
    let known: HashSet<_> = words.iter().map(|w| w.text.to_lowercase()).collect();
    let mut result = vec![];
    for range in ranges {
        let record = groups.next().context("Incomplete dictionary response")?;
        let line = &body[range.clone()];
        let offsets: Vec<_> = line.char_indices().map(|(idx, _)| idx).collect();
        for item in record.lines().filter(|l| l.starts_with(['&', '#', '?'])) {
            let (description, options) = item.split_once(": ").unwrap_or((item, ""));
            let mut fields = description.split_whitespace().skip(1);
            let word = fields.next().context("Missing reported word")?;
            let scalar = fields
                .last()
                .and_then(|n| n.parse::<usize>().ok())
                .and_then(|n| n.checked_sub(1))
                .context("Invalid word position")?;
            let index = *offsets
                .get(scalar)
                .context("Word position is outside the checked line")?;
            ensure!(
                line[index..].starts_with(word),
                "Dictionary word differs from draft at its reported position"
            );
            if known.contains(&word.to_lowercase()) {
                continue;
            }
            let suggestions = options
                .split(", ")
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect();
            result.push(Miss {
                word: word.to_owned(),
                range: range.start + index..range.start + index + word.len(),
                suggestions,
            });
        }
    }
    Ok(result)
}
#[cfg(test)]
mod tests;
