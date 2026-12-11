use super::*;
use std::fs;
use uuid::Uuid;

struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        let p = std::env::temp_dir().join(format!("gds-contact-test-{}", Uuid::new_v4()));
        fs::create_dir(&p).unwrap();
        Self(p)
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn reviewed_contacts_are_bound_to_source_and_concurrent_destination() {
    let tmp = Temp::new();
    let p = tmp.0.join("list.csv");
    let input = "姓名,电子邮件,工作邮箱\r\n同名,one@example.test,alias@example.test\r\n同名,two@example.test,\r\n";
    fs::write(&p, input).unwrap();
    let make = || prepare(ContactKind::Csv, &p, &CsvMap::default(), &|| true, &tmp.0).unwrap();
    let (plan, rows) = make();
    assert_eq!(
        rows.iter().map(|r| r.state).collect::<Vec<_>>(),
        [State::New, State::New]
    );
    assert!(!tmp.0.join("contacts.sqlite3").exists());
    fs::write(&p, input.replace("one@", "new@")).unwrap();
    assert!(apply_to(&plan, &|| true, &tmp.0).is_err());
    fs::write(&p, input).unwrap();
    let mut book = Book::open(&tmp.0).unwrap();
    book.save_person(None, "Changed", &["alias@example.test".into()])
        .unwrap();
    let result = apply_to(&plan, &|| true, &tmp.0).unwrap();
    assert_eq!(result.completed, 1);
    assert_eq!(result.failures.len(), 1);
    assert_eq!(book.catalogue().unwrap().people.len(), 2);
    let (_, rows) = make();
    assert_eq!(
        [rows[0].state, rows[1].state],
        [State::Conflict, State::Existing]
    );
}

#[test]
fn cancel_after_one_then_resume_without_duplicates() {
    let tmp = Temp::new();
    let p = tmp.0.join("three.csv");
    fs::write(&p, "name,email\nA,a@x.test\nB,b@x.test\nC,c@x.test\n").unwrap();
    let (plan, _) = prepare(ContactKind::Csv, &p, &CsvMap::default(), &|| true, &tmp.0).unwrap();
    let running = || !tmp.0.join("contacts.sqlite3").exists();
    let first = apply_to(&plan, &running, &tmp.0).unwrap();
    assert!(first.cancelled);
    assert_eq!(first.completed, 1);
    let second = apply_to(&plan, &|| true, &tmp.0).unwrap();
    assert_eq!(second.completed, 2);
    assert_eq!(second.skipped.len(), 1);
    assert_eq!(apply_to(&plan, &|| true, &tmp.0).unwrap().completed, 0);
}

#[test]
fn unfold_unicode_bytes_and_detect_uid_conflicts_in_both_directions() {
    let tmp = Temp::new();
    let p = tmp.0.join("card.vcf");
    let mut raw = b"BEGIN:VCARD\r\nVERSION:4.0\r\nFN:".to_vec();
    let name = "许";
    raw.extend(&name.as_bytes()[..1]);
    raw.extend(b"\r\n ");
    raw.extend(&name.as_bytes()[1..]);
    raw.extend(b"\r\nUID:urn:uuid:1234\r\nitem1.EMAIL;TYPE=\"work:preferred\":x@local.test\r\nEND:VCARD\r\n");
    fs::write(&p, &raw).unwrap();
    let make = || prepare(ContactKind::Vcard, &p, &CsvMap::default(), &|| true, &tmp.0).unwrap();
    let (plan, rows) = make();
    assert_eq!(rows[0].state, State::New);
    assert!(rows[0].target.starts_with(name));
    assert_eq!(apply_to(&plan, &|| true, &tmp.0).unwrap().completed, 1);
    let other = "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Other\r\nUID:urn:uuid:1234\r\nEMAIL:another@local.test\r\nEND:VCARD\r\n";
    fs::write(&p, other).unwrap();
    assert_eq!(make().1[0].state, State::Conflict);
    raw.extend(other.as_bytes());
    fs::write(&p, raw).unwrap();
    assert!(make().1.iter().all(|r| r.state == State::Conflict));
}

#[test]
fn parallel_apply_and_manual_contacts_preserve_uid_identity() {
    let tmp = Temp::new();
    let source = tmp.0.join("person.vcf");
    let original =
        "BEGIN:VCARD\nVERSION:4.0\nFN:Office\nEMAIL:hello@x.test\nUID:identity-1\nEND:VCARD\n";
    fs::write(&source, original).unwrap();
    let make = || {
        prepare(
            ContactKind::Vcard,
            &source,
            &CsvMap::default(),
            &|| true,
            &tmp.0,
        )
        .unwrap()
    };
    let (plan, _) = make();
    let start = std::sync::Barrier::new(3);
    let run = || {
        start.wait();
        apply_to(&plan, &|| true, &tmp.0).unwrap()
    };
    let (first, second) = std::thread::scope(|scope| {
        let first = scope.spawn(run);
        let second = scope.spawn(run);
        start.wait();
        Book::open(&tmp.0)
            .unwrap()
            .save_person(None, "Manual", &["manual@x.test".into()])
            .unwrap();
        (first.join().unwrap(), second.join().unwrap())
    });
    assert!(first.failures.is_empty() && second.failures.is_empty());
    assert_eq!(first.completed + second.completed, 1);
    assert_eq!(first.skipped.len() + second.skipped.len(), 1);
    assert_eq!(
        Book::open(&tmp.0)
            .unwrap()
            .catalogue()
            .unwrap()
            .people
            .len(),
        2
    );
    fs::write(
        &source,
        original
            .replace("Office", "Manual")
            .replace("hello@", "manual@")
            .replace("identity-1", "manual-uid"),
    )
    .unwrap();
    let (exact, rows) = make();
    assert_eq!(rows[0].state, State::Existing);
    assert_eq!(apply_to(&exact, &|| true, &tmp.0).unwrap().completed, 0);
    fs::write(
        &source,
        original
            .replace("Office", "Manual")
            .replace("hello@", "changed@")
            .replace("identity-1", "manual-uid"),
    )
    .unwrap();
    assert_eq!(make().1[0].state, State::Conflict);
}

#[test]
fn preview_reads_committed_contacts_while_the_first_writer_initializes_the_book() -> Result<()> {
    let tmp = Temp::new();
    let source = tmp.0.join("person.csv");
    fs::write(&source, "name,email\nA,a@x.test\n")?;
    let mut writer = rusqlite::Connection::open(tmp.0.join("contacts.sqlite3"))?;
    let pending = writer.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    pending.execute_batch("CREATE TABLE people(id TEXT PRIMARY KEY)")?;
    let (plan, rows) = prepare(
        ContactKind::Csv,
        &source,
        &CsvMap::default(),
        &|| true,
        &tmp.0,
    )?;
    assert_eq!(rows[0].state, State::New);
    pending.rollback()?;
    assert_eq!(apply_to(&plan, &|| true, &tmp.0)?.completed, 1);
    Ok(())
}
