use super::*;

#[test]
fn resolves_unambiguous_code_languages_and_keeps_data_out_of_code() {
    assert_eq!(
        code_language_for_filename(OsStr::new("main.zig")),
        Some("Zig")
    );
    assert_eq!(
        code_language_for_filename(OsStr::new("flake.nix")),
        Some("Nix")
    );
    assert_eq!(
        code_language_for_filename(OsStr::new("Dockerfile")),
        Some("Dockerfile")
    );
    assert_eq!(
        code_language_for_filename(OsStr::new("justfile")),
        Some("Just")
    );
    assert_eq!(code_language_for_filename(OsStr::new("notes.txt")), None);
    assert_eq!(code_language_for_filename(OsStr::new("README.md")), None);
    assert_eq!(code_language_for_filename(OsStr::new("config.json")), None);
    assert_eq!(code_language_for_filename(OsStr::new("data.bin")), None);

    assert_eq!(
        disambiguation_fallback(OsStr::new("index.ts")),
        Some(LinguistFallback::Code("TypeScript"))
    );
    assert_eq!(
        disambiguation_fallback(OsStr::new("App.tsx")),
        Some(LinguistFallback::Code("TSX"))
    );
    assert_eq!(
        disambiguation_fallback(OsStr::new("go.mod")),
        Some(LinguistFallback::Data("Go Module"))
    );

    assert!(is_code_text("text/rust", Some(OsStr::new("lib.rs"))));
    assert!(is_code_text("text/x-python", None));
    assert!(is_code_text("text/html", Some(OsStr::new("index.html"))));
    assert!(is_code_text("text/css", Some(OsStr::new("app.css"))));
    assert!(!is_code_text("text/plain", Some(OsStr::new("readme.txt"))));
    assert!(!is_code_text("text/csv", Some(OsStr::new("table.csv"))));

    assert!(is_data_format(
        "application/json",
        Some(OsStr::new("a.json"))
    ));
    assert!(is_data_format("application/xml", Some(OsStr::new("a.xml"))));
    assert!(!is_data_format("text/javascript", Some(OsStr::new("a.js"))));
}
