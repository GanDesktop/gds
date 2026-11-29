use super::*;
use tempfile::tempdir;

#[test]
fn prose_ranges_follow_utf8_through_quoted_replies_and_code() {
    let body = "😀 Hello.\r\n > quoote\n\u{60}inline_code\u{60} wrd\n~~~rust\ncodde\n~~~\n    indented\n\u{60}unmatched.\n";
    let list = scan::prose(body, &Settings::default());
    assert_eq!(
        list.into_iter().map(|r| &body[r]).collect::<Vec<_>>(),
        ["😀 Hello.", " wrd", "\u{60}unmatched."]
    );
    let all = scan::prose(
        body,
        &Settings {
            skip_code: false,
            skip_quotes: false,
            ..Default::default()
        },
    );
    assert!(all.iter().any(|r| &body[r.clone()] == " > quoote"));
    assert!(all.iter().any(|r| &body[r.clone()] == "codde"));
}

#[test]
fn vocabulary_and_preferences_survive_reopen_per_language() -> Result<()> {
    let dir = tempdir()?;
    let db = Dictionary::open(dir.path())?;
    let ignore = Word {
        text: "XyzTerms".into(),
        ignored: true,
    };
    db.remember("en_US", &ignore)?;
    db.configure(&Settings {
        language: "de_DE".into(),
        skip_quotes: false,
        skip_code: true,
    })?;
    drop(db);
    let db = Dictionary::open(dir.path())?;
    assert_eq!(db.words("en_US")?, [ignore]);
    assert!(db.words("de_DE")?.is_empty());
    assert_eq!(db.settings()?.language, "de_DE");
    assert!(!db.settings()?.skip_quotes);
    db.forget("en_US", "xyzterms")?;
    assert!(db.words("en_US")?.is_empty());
    Ok(())
}

#[test]
#[ignore = "uses real Enchant English and German dictionaries in the mail development shell"]
fn installed_system_engines_return_verified_byte_ranges_and_language_specific_replacements()
-> Result<()> {
    let langs = languages()?;
    assert!(langs.iter().any(|l| l == "en_US") && langs.iter().any(|l| l == "de_DE"));
    let body = "😀 speling speling\n> quoote\n\u{60}codde\u{60}";
    let en = Settings {
        language: "en_US".into(),
        ..Default::default()
    };
    let hits = check(body, &en, &[])?;
    assert_eq!(hits.len(), 2);
    for h in &hits {
        assert_eq!(&body[h.range.clone()], "speling");
        assert!(h.suggestions.iter().any(|s| s == "spelling"));
    }
    assert!(
        check(
            body,
            &en,
            &[Word {
                text: "Speling".into(),
                ignored: false
            }]
        )?
        .is_empty()
    );
    let de = Settings {
        language: "de_DE".into(),
        ..Default::default()
    };
    let hits = check("Das Huas ist offen.", &de, &[])?;
    assert!(
        hits.iter()
            .any(|h| h.word == "Huas" && h.suggestions.iter().any(|s| s == "Haus"))
    );
    Ok(())
}

#[test]
fn older_issues_retain_their_own_context_and_cannot_replace_changed_text() {
    let old = Review {
        body: "é😀 speling".into(),
        settings: Settings::default(),
        languages: Vec::new(),
        words: Vec::new(),
        issues: vec![Miss {
            word: "speling".into(),
            range: 7..14,
            suggestions: vec![],
        }],
    };
    let issue = &old.issues[0];
    assert_eq!(old.context(issue), "é😀 speling");
    assert_eq!(old.replacement_range(&old.body, issue), Some(7..14));
    assert_eq!(old.replacement_range("😀", issue), None);
    assert_eq!(old.replacement_range("中😀speling", issue), None);
}
