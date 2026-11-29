//! RFC 4180 quoting, escaped double quotes, and multiline fields are handled by
//! the csv crate. Explicit mappings name header columns, not positional indices.
//! Source files are UTF-8, including an optional UTF-8 BOM used by Excel.
use super::*;
use anyhow::{Context, bail};
use csv::{ReaderBuilder, StringRecord};

fn normalized(label: &str) -> String {
    label
        .trim_start_matches('\u{feff}')
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}
fn is_name(label: &str) -> bool {
    matches!(
        label,
        "name"
            | "fullname"
            | "displayname"
            | "formattedname"
            | "姓名"
            | "全名"
            | "显示名称"
            | "显示名"
            | "联系人姓名"
            | "名称"
    )
}
fn is_email(label: &str) -> bool {
    let label = label.trim_end_matches(char::is_numeric);
    matches!(
        label,
        "email"
            | "mail"
            | "emailaddress"
            | "primaryemail"
            | "secondaryemail"
            | "homeemail"
            | "workemail"
            | "邮箱"
            | "电子邮箱"
            | "邮箱地址"
            | "电子邮件"
            | "电子邮件地址"
            | "邮件地址"
            | "主要电子邮件"
            | "次要电子邮件"
            | "备用邮箱"
            | "工作邮箱"
            | "个人邮箱"
    ) || label.strip_prefix("email").is_some_and(|rest| {
        rest.trim_start_matches(char::is_numeric) == "value"
            || rest.trim_start_matches(char::is_numeric) == "address"
    }) || label
        .strip_prefix("电子邮件")
        .is_some_and(|rest| matches!(rest.trim_start_matches(char::is_numeric), "值" | "地址"))
}
fn column(headers: &StringRecord, label: &str) -> Result<usize> {
    let mut indices = headers
        .iter()
        .enumerate()
        .filter(|(_, h)| h.trim() == label.trim())
        .map(|(i, _)| i);
    let i = indices
        .next()
        .with_context(|| format!("CSV column not found: {label}"))?;
    ensure!(indices.next().is_none(), "Ambiguous CSV header: {label}");
    Ok(i)
}
enum Name {
    Full(usize),
    Parts(Vec<usize>, &'static str),
}

impl Name {
    fn detect(headers: &StringRecord, configured: &str) -> Result<Self> {
        if !configured.trim().is_empty() {
            return Ok(Self::Full(column(headers, configured)?));
        }
        let labels: Vec<_> = headers.iter().map(normalized).collect();
        let find = |matches: &dyn Fn(&str) -> bool| -> Result<Option<usize>> {
            let mut rows = labels
                .iter()
                .enumerate()
                .filter(|(_, h)| matches(h))
                .map(|(i, _)| i);
            let first = rows.next();
            ensure!(
                rows.next().is_none(),
                "Several name columns match; specify a name column"
            );
            Ok(first)
        };
        if let Some(i) = find(&is_name)? {
            return Ok(Self::Full(i));
        }
        let given = find(&|s| matches!(s, "firstname" | "givenname" | "名" | "名字"))?;
        let family = find(&|s| matches!(s, "lastname" | "familyname" | "surname" | "姓" | "姓氏"))?;
        let middle = find(&|s| matches!(s, "middlename" | "additionalname" | "中间名"))?;
        let asian = [given, family]
            .into_iter()
            .flatten()
            .any(|i| !labels[i].is_ascii());
        let ordered = if asian {
            [family, middle, given]
        } else {
            [given, middle, family]
        };
        Ok(Self::Parts(
            ordered.into_iter().flatten().collect(),
            if asian { "" } else { " " },
        ))
    }
    fn columns(&self) -> Vec<usize> {
        match self {
            Self::Full(i) => vec![*i],
            Self::Parts(v, _) => v.clone(),
        }
    }
    fn read(&self, record: &StringRecord) -> String {
        match self {
            Self::Full(i) => record[*i].to_owned(),
            Self::Parts(v, separator) => v
                .iter()
                .map(|i| record[*i].trim())
                .filter(|v| !v.is_empty())
                .collect::<Vec<_>>()
                .join(separator),
        }
    }
}

struct Mapping {
    name: Name,
    emails: Vec<usize>,
    rest: Vec<(usize, String)>,
}
impl Mapping {
    fn new(headers: &StringRecord, map: &CsvMap) -> Result<Self> {
        let name = Name::detect(headers, &map.name)?;
        let emails: Vec<usize> = if map.emails.is_empty() {
            headers
                .iter()
                .enumerate()
                .filter(|(_, h)| is_email(&normalized(h)))
                .map(|(i, _)| i)
                .collect()
        } else {
            map.emails
                .iter()
                .map(|h| column(headers, h))
                .collect::<Result<_>>()?
        };
        ensure!(
            !emails.is_empty(),
            "No email column found. Set an email column explicitly."
        );
        let names = name.columns();
        let used: HashSet<_> = emails
            .iter()
            .copied()
            .chain(names.iter().copied())
            .collect();
        ensure!(
            used.len() == emails.len() + names.len(),
            "A CSV column is mapped more than once"
        );
        let rest = headers
            .iter()
            .enumerate()
            .filter(|(i, _)| !used.contains(i))
            .map(|(i, v)| (i, v.to_owned()))
            .collect();
        Ok(Self { name, emails, rest })
    }
}

fn addresses(value: &str) -> Result<Vec<String>> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(Vec::new());
    }
    if !value.contains('"') && (value.contains(';') || value.contains('；')) {
        return value
            .split([';', '；'])
            .filter(|s| !s.trim().is_empty())
            .map(crate::entities::identity::mailbox)
            .collect();
    }
    mailparse::addrparse(value)?
        .iter()
        .map(|address| match address {
            mailparse::MailAddr::Single(a) => Ok(a.addr.clone()),
            mailparse::MailAddr::Group(_) => {
                bail!("Group expressions cannot be mapped to one person's email")
            }
        })
        .collect()
}

pub(super) fn parse(
    input: &mut dyn Read,
    map: &CsvMap,
    running: &dyn Fn() -> bool,
) -> Result<Vec<Item>> {
    let mut reader = ReaderBuilder::new().from_reader(input);
    let headers = match reader.headers() {
        Ok(h) => h.clone(),
        Err(e) => {
            return Ok(vec![Item::issue(
                "CSV header".into(),
                State::Failed,
                e.to_string(),
            )]);
        }
    };
    let mapping = match Mapping::new(&headers, map) {
        Ok(m) => m,
        Err(e) => {
            return Ok(vec![Item::issue(
                "CSV header".into(),
                State::Unsupported,
                e.to_string(),
            )]);
        }
    };
    let mut items = Vec::new();
    for (i, record) in reader.records().enumerate() {
        ensure!(running(), "Migration preview cancelled");
        let source = format!("CSV record {}", i + 2);
        match record {
            Err(e) => items.push(Item::issue(source, State::Failed, e.to_string())),
            Ok(record) => {
                let name = mapping.name.read(&record);
                let person = (|| {
                    let mut emails = Vec::new();
                    for &i in &mapping.emails {
                        emails.extend(addresses(&record[i])?);
                    }
                    Candidate::new(&name, &emails, None)
                })();
                let extra = mapping
                    .rest
                    .iter()
                    .filter(|(i, _)| !record[*i].trim().is_empty())
                    .map(|(_, h)| h.clone())
                    .collect();
                items.push(Item::contact(source, person, extra));
            }
        }
    }
    Ok(items)
}
