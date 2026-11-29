use super::*;

fn fixture_classifier(root: &Path) -> ExecutableClassifier {
    let mime_dir = root.join("mime");
    fs::create_dir_all(&mime_dir).expect("create mime dir");
    fs::write(
        mime_dir.join("aliases"),
        "application/x-pdf application/pdf\ntext/x-shellscript application/x-shellscript\n",
    )
    .expect("write aliases");
    fs::write(
        mime_dir.join("subclasses"),
        concat!(
            "application/x-shellscript application/x-executable\n",
            "application/x-shellscript text/plain\n",
            "text/x-python application/x-executable\n",
            "text/markdown text/plain\n",
            "image/svg+xml application/xml\n",
        ),
    )
    .expect("write subclasses");
    fs::write(
        mime_dir.join("globs2"),
        concat!(
            "50:application/x-shellscript:*.sh\n",
            "50:text/x-python:*.py\n",
            "50:application/pdf:*.pdf\n",
            "50:text/plain:*.txt\n",
            "50:text/markdown:*.md\n",
            "50:image/svg+xml:*.svg\n",
            "50:text/html:*.html\n",
            "50:application/vnd.openxmlformats-officedocument.wordprocessingml.document:*.docx\n",
        ),
    )
    .expect("write globs2");
    ExecutableClassifier::from_mime_dirs(&[mime_dir])
}

#[test]
fn allows_non_executable_documents_and_blocks_binaries_scripts_and_disguised_files() {
    let dir = tempfile::tempdir().expect("tempdir");
    let classifier = fixture_classifier(dir.path());

    let allowed = [
        ("report.pdf", b"%PDF-1.7\n1 0 obj\n".as_slice()),
        ("notes.txt", b"plain text notes\n"),
        ("README.md", b"# Heading\nbody\n"),
        ("icon.svg", b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>"),
        ("doc.docx", b"PK\x03\x04dummy-zip"),
        ("index.html", b"<!doctype html><html></html>"),
        (
            "cert.pem",
            b"-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----\n",
        ),
    ];
    for (name, content) in allowed {
        let path = dir.path().join(name);
        assert!(
            !classifier.requires_application(&path, &path, content),
            "expected document {name} with +x to open directly"
        );
    }

    let blocked = [
        ("run.sh", b"echo hello without shebang\n".as_slice()),
        ("tool.py", b"print('hi')\n"),
        ("disguised.pdf", b"\x7fELF\x02\x01\x01\x00\0\0\0\0\0\0\0\0"),
        ("disguised.txt", b"#!/bin/sh\nexit 0\n"),
        (
            "disguised.md",
            b"[Desktop Entry]\nType=Application\nExec=sh\n",
        ),
        ("win.bin", b"MZ\x90\x00\x03\x00\x00\x00"),
    ];
    for (name, content) in blocked {
        let path = dir.path().join(name);
        assert!(
            classifier.requires_application(&path, &path, content),
            "expected executable/disguised {name} to require application chooser"
        );
    }
}

#[test]
fn resolves_mime_aliases_and_subclasses() {
    let dir = tempfile::tempdir().expect("tempdir");
    let classifier = fixture_classifier(dir.path());

    assert!(classifier.is_executable_mime("text/x-shellscript"));
    assert!(classifier.is_executable_mime("text/x-python"));
    assert!(!classifier.is_executable_mime("application/x-pdf"));
    assert!(!classifier.is_executable_mime("text/markdown"));
}
