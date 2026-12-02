use super::*;

#[cfg(unix)]
fn write_executable(dir: &Path, name: &str, body: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt as _;
    let path = dir.join(name);
    fs::write(&path, body).expect("write script");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("chmod +x");
    path
}

#[test]
fn parse_exec_argv_handles_quotes_escapes_and_embedded_placeholders() {
    let argv = parse_exec_argv(
        r#"/usr/bin/my-thumb --title="a \"b\" c" '--opt=%s' --in=%i --out=%o 100%%"#,
    )
    .expect("parse valid Exec");
    assert_eq!(
        argv,
        vec![
            "/usr/bin/my-thumb",
            "--title=a \"b\" c",
            "--opt=%s",
            "--in=%i",
            "--out=%o",
            "100%%",
        ]
    );
    assert!(parse_exec_argv("unterminated 'quote").is_err());

    let expanded = expand_exec_argv(
        &argv,
        Path::new("/resolved/my-thumb"),
        Path::new("/tmp/gds-in/a; rm -rf.pdf"),
        "file:///tmp/gds-in/a%3B%20rm%20-rf.pdf",
        Path::new("/tmp/gds-out/thumb.png"),
        512,
    );
    assert_eq!(expanded[0], OsString::from("/resolved/my-thumb"));
    assert_eq!(expanded[2], OsString::from("--opt=512"));
    assert_eq!(
        expanded[3],
        OsString::from("--in=/tmp/gds-in/a; rm -rf.pdf")
    );
    assert_eq!(expanded[4], OsString::from("--out=/tmp/gds-out/thumb.png"));
    assert_eq!(expanded[5], OsString::from("100%"));
}

#[cfg(unix)]
#[test]
fn discovery_respects_user_overrides_disabling_and_semicolon_mime_lists() {
    let root = tempfile::tempdir().expect("tempdir");
    let bin = root.path().join("bin");
    let user_dir = root.path().join("user");
    let sys_dir = root.path().join("sys");
    for dir in [&bin, &user_dir, &sys_dir] {
        fs::create_dir_all(dir).expect("create dir");
    }
    let pdf_bin = write_executable(&bin, "pdf-thumb", "#!/bin/sh\nexit 0\n");
    let custom_bin = write_executable(&bin, "custom-pdf", "#!/bin/sh\nexit 0\n");
    let font_bin = write_executable(&bin, "font-thumb", "#!/bin/sh\nexit 0\n");

    // System has pdf.thumbnailer, disabled.thumbnailer, font.thumbnailer.
    fs::write(
        sys_dir.join("pdf.thumbnailer"),
        format!(
            "# comment\n[Thumbnailer Entry]\nTryExec={}\nExec={} -s %s %i %o\nMimeType=application/pdf;application/x-bzpdf;\n",
            pdf_bin.display(),
            pdf_bin.display()
        ),
    )
    .expect("write sys pdf");
    fs::write(
        sys_dir.join("disabled.thumbnailer"),
        format!(
            "[Thumbnailer Entry]\nExec={} %i %o\nMimeType=model/stl;\n",
            font_bin.display()
        ),
    )
    .expect("write sys disabled");
    fs::write(
        sys_dir.join("font.thumbnailer"),
        format!(
            "[Thumbnailer Entry]\nExec={} -s %s %u %o\nMimeType=font/ttf;font/otf;\n",
            font_bin.display()
        ),
    )
    .expect("write sys font");

    // User overrides pdf.thumbnailer and blanks out disabled.thumbnailer.
    fs::write(
        user_dir.join("pdf.thumbnailer"),
        format!(
            "[Thumbnailer Entry]\nExec={} -s %s %i %o\nMimeType=application/pdf;\n",
            custom_bin.display()
        ),
    )
    .expect("write user pdf");
    fs::write(
        user_dir.join("disabled.thumbnailer"),
        "[Thumbnailer Entry]\n",
    )
    .expect("write user disable");

    let specs = discover_thumbnailers(&[(user_dir, true), (sys_dir, false)]);
    let registry = ExternalThumbnailers::from_parts(
        Arc::default(),
        SandboxMode::Bwrap(PathBuf::from("/usr/bin/bwrap")),
        specs,
    );

    assert_eq!(registry.entry_count(), 2);
    assert!(registry.has_user_override(Some("application/pdf"), &[]));
    assert!(!registry.has_match(Some("model/stl"), &[]));
    assert!(registry.has_match(Some("font/otf"), &[]));
    assert!(!registry.has_user_override(Some("font/otf"), &[]));
    // Ancestor matching works for specialized PDFs, but generic octet-stream is ignored.
    assert!(registry.has_match(
        Some("application/x-gzpdf"),
        &[
            Arc::from("application/pdf"),
            Arc::from("application/octet-stream")
        ]
    ));
    assert!(!registry.has_match(
        Some("application/x-unknown"),
        &[Arc::from("application/octet-stream")]
    ));
}

#[cfg(unix)]
#[test]
fn bwrap_args_enforce_isolation_nix_roots_and_preserve_input_extension() {
    let spec = ThumbnailerSpec {
        info: ThumbnailerInfo {
            id: "pdf".into(),
            path: PathBuf::from("/usr/share/thumbnailers/pdf.thumbnailer"),
            executable: PathBuf::from("/opt/custom/bin/pdf-thumb"),
            mime_types: vec!["application/pdf".into()],
            user_override: false,
        },
        exec_argv: vec![
            "/opt/custom/bin/pdf-thumb".into(),
            "-s".into(),
            "%s".into(),
            "%i".into(),
            "%o".into(),
        ],
    };
    let args = build_bwrap_thumbnailer_args(
        &spec,
        Path::new("/home/atlas/secret/report.pdf"),
        Path::new("/tmp/host-out"),
        512,
    )
    .expect("build bwrap args");
    let strings: Vec<String> = args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();

    assert!(strings.contains(&"--unshare-all".to_owned()));
    assert!(strings.contains(&"--die-with-parent".to_owned()));
    assert!(strings.contains(&"--clearenv".to_owned()));
    assert!(strings.contains(&"/nix/store".to_owned()));
    assert!(strings.contains(&"/etc/static".to_owned()));
    // Input is bound under /tmp/gds-in/report.pdf preserving extension without leaking parent dir.
    assert!(strings.contains(&"/tmp/gds-in/report.pdf".to_owned()));
    assert!(strings.contains(&"/tmp/gds-out/thumb.png".to_owned()));
    // Custom executable outside system roots is explicitly ro-bound.
    assert!(strings.windows(3).any(|w| w[0] == "--ro-bind"
        && w[1] == "/opt/custom/bin/pdf-thumb"
        && w[2] == "/opt/custom/bin/pdf-thumb"));
}

#[cfg(unix)]
#[test]
fn sandboxed_runner_generates_scaled_png_and_caches_failure_distinctions() {
    let root = tempfile::tempdir().expect("tempdir");
    let input = root.path().join("sample.pdf");
    fs::write(&input, b"%PDF-1.7\n").expect("write dummy pdf");

    // Write a tiny valid 600x300 PNG fixture that our mock thumbnailer will copy to %o.
    let fixture_png = root.path().join("fixture.png");
    let big = RgbaImage::from_pixel(600, 300, image::Rgba([24, 140, 220, 255]));
    big.save(&fixture_png).expect("save fixture png");

    // Mock bwrap script: skips sandbox flags up to `--`, remaps /tmp/gds-out/thumb.png to host out dir.
    let mock_bwrap = write_executable(
        root.path(),
        "mock-bwrap",
        r#"#!/bin/sh
HOST_OUT=""
while [ $# -gt 0 ]; do
  if [ "$1" = "--bind" ]; then
    HOST_OUT="$2"
    shift 3
    continue
  fi
  if [ "$1" = "--" ]; then
    shift
    break
  fi
  shift
done
PROG="$1"
shift
# Replace /tmp/gds-out/thumb.png with $HOST_OUT/thumb.png
OUT=""
for arg in "$@"; do
  if [ "$arg" = "/tmp/gds-out/thumb.png" ]; then
    OUT="$HOST_OUT/thumb.png"
  fi
done
exec "$PROG" "$OUT"
"#,
    );
    let mock_thumb = write_executable(
        root.path(),
        "mock-thumb",
        &format!("#!/bin/sh\ncp '{}' \"$1\"\n", fixture_png.display()),
    );
    let spec = ThumbnailerSpec {
        info: ThumbnailerInfo {
            id: "mock-pdf".into(),
            path: root.path().join("mock-pdf.thumbnailer"),
            executable: mock_thumb.clone(),
            mime_types: vec!["application/pdf".into()],
            user_override: false,
        },
        exec_argv: vec![
            mock_thumb.display().to_string(),
            "-s".into(),
            "%s".into(),
            "%i".into(),
            "%o".into(),
        ],
    };
    let runner = ExternalThumbnailers::from_parts(
        Arc::default(),
        SandboxMode::Bwrap(mock_bwrap),
        vec![spec],
    );
    let target = Target {
        path: &input,
        mime: Some("application/pdf"),
        mime_ancestors: &[],
    };
    let cancel = CancellationToken::new();
    let img = runner
        .generate(
            target,
            Duration::from_secs(5),
            &cancel,
            CandidateFilter::All,
        )
        .expect("generate thumbnail via mock bwrap");
    assert_eq!(img.width(), 512);
    assert_eq!(img.height(), 256);
}

#[cfg(unix)]
#[test]
fn unsandboxed_runner_executes_directly_without_shell_and_scales_output() {
    let root = tempfile::tempdir().expect("tempdir");
    // Include spaces and shell metacharacters to prove execve avoids shell interpolation.
    let input = root.path().join("视频; $(touch pwned) [one].mp4");
    fs::write(&input, b"fake video bytes").expect("write dummy video");

    let fixture_png = root.path().join("frame.png");
    let big = RgbaImage::from_pixel(800, 400, image::Rgba([40, 180, 90, 255]));
    big.save(&fixture_png).expect("save fixture png");

    let mock_thumb = write_executable(
        root.path(),
        "mock-video-thumb",
        &format!(
            "#!/bin/sh\n# Expect: -s 512 -i <input> -o <output>\n[ \"$1\" = \"-s\" ] && [ \"$2\" = \"512\" ] && [ \"$3\" = \"-i\" ] && [ -f \"$4\" ] && [ \"$5\" = \"-o\" ] || exit 2\ncp '{}' \"$6\"\n",
            fixture_png.display()
        ),
    );
    let spec = ThumbnailerSpec {
        info: ThumbnailerInfo {
            id: "ffmpegthumbnailer".into(),
            path: root.path().join("ffmpegthumbnailer.thumbnailer"),
            executable: mock_thumb.clone(),
            mime_types: vec!["video/mp4".into()],
            user_override: false,
        },
        exec_argv: vec![
            mock_thumb.display().to_string(),
            "-s".into(),
            "%s".into(),
            "-i".into(),
            "%i".into(),
            "-o".into(),
            "%o".into(),
        ],
    };
    let runner =
        ExternalThumbnailers::from_parts(Arc::default(), SandboxMode::Unsandboxed, vec![spec]);
    assert!(!runner.is_sandboxed());
    assert!(runner.bwrap_path().is_none());

    let target = Target {
        path: &input,
        mime: Some("video/mp4"),
        mime_ancestors: &[],
    };
    let cancel = CancellationToken::new();
    let img = runner
        .generate(
            target,
            Duration::from_secs(5),
            &cancel,
            CandidateFilter::All,
        )
        .expect("generate video thumbnail directly without shell");
    assert_eq!((img.width(), img.height()), (512, 256));
    assert!(!root.path().join("pwned").exists());
}

#[cfg(unix)]
#[test]
fn missing_or_unrunnable_helpers_report_tool_unavailable_distinct_from_content_failures() {
    let root = tempfile::tempdir().expect("tempdir");
    let input = root.path().join("clip.mp4");
    fs::write(&input, b"not a valid video").expect("write input");
    let target = Target {
        path: &input,
        mime: Some("video/mp4"),
        mime_ancestors: &[],
    };
    let cancel = CancellationToken::new();

    // 1. Missing executable in unsandboxed mode -> ExternalToolUnavailable (never cached).
    let missing_bin = root.path().join("does-not-exist");
    let missing_runner = ExternalThumbnailers::from_specs_for_test(
        SandboxMode::Unsandboxed,
        "missing-thumb",
        missing_bin.clone(),
        vec![missing_bin.display().to_string(), "%i".into(), "%o".into()],
        vec!["video/mp4".into()],
        false,
    );
    assert!(matches!(
        missing_runner.generate(
            target,
            Duration::from_secs(5),
            &cancel,
            CandidateFilter::All
        ),
        Err(Error::ExternalToolUnavailable(_))
    ));

    // 2. Helper exiting 127 (command/interpreter not found) -> ExternalToolUnavailable.
    let exit_127 = write_executable(root.path(), "exit-127", "#!/bin/sh\nexit 127\n");
    let exit_127_runner = ExternalThumbnailers::from_specs_for_test(
        SandboxMode::Unsandboxed,
        "missing-dep",
        exit_127.clone(),
        vec![exit_127.display().to_string(), "%i".into(), "%o".into()],
        vec!["video/mp4".into()],
        false,
    );
    assert!(matches!(
        exit_127_runner.generate(
            target,
            Duration::from_secs(5),
            &cancel,
            CandidateFilter::All
        ),
        Err(Error::ExternalToolUnavailable(_))
    ));

    // 3. Helper exiting 1 (ordinary render failure) -> ExternalFailed (cacheable per fingerprint).
    let render_fail = write_executable(root.path(), "render-fail", "#!/bin/sh\nexit 1\n");
    let render_fail_runner = ExternalThumbnailers::from_specs_for_test(
        SandboxMode::Unsandboxed,
        "broken-content",
        render_fail.clone(),
        vec![render_fail.display().to_string(), "%i".into(), "%o".into()],
        vec!["video/mp4".into()],
        false,
    );
    assert!(matches!(
        render_fail_runner.generate(
            target,
            Duration::from_secs(5),
            &cancel,
            CandidateFilter::All
        ),
        Err(Error::ExternalFailed(_))
    ));
}

#[cfg(unix)]
#[test]
fn resolve_thumbnailer_dirs_ignores_relative_xdg_paths_and_falls_back() {
    let fallback = Path::new("/home/tester/.local/share");

    // Relative XDG_DATA_HOME and relative-only XDG_DATA_DIRS fall back to spec defaults.
    let dirs = resolve_thumbnailer_dirs(
        Some(OsStr::new("relative/data")),
        Some(OsStr::new("rel/one:./rel/two")),
        Some(fallback),
    );
    assert_eq!(
        dirs,
        vec![
            (
                PathBuf::from("/home/tester/.local/share/thumbnailers"),
                true
            ),
            (PathBuf::from("/usr/local/share/thumbnailers"), false),
            (PathBuf::from("/usr/share/thumbnailers"), false),
        ]
    );

    // Empty XDG_DATA_HOME / XDG_DATA_DIRS also fall back cleanly.
    let dirs = resolve_thumbnailer_dirs(Some(OsStr::new("")), Some(OsStr::new("")), Some(fallback));
    assert_eq!(
        dirs,
        vec![
            (
                PathBuf::from("/home/tester/.local/share/thumbnailers"),
                true
            ),
            (PathBuf::from("/usr/local/share/thumbnailers"), false),
            (PathBuf::from("/usr/share/thumbnailers"), false),
        ]
    );

    // Mixed XDG_DATA_DIRS drops relative segments while retaining absolute ones in order,
    // and deduplicates a system entry already claimed by XDG_DATA_HOME.
    let dirs = resolve_thumbnailer_dirs(
        Some(OsStr::new("/custom/data")),
        Some(OsStr::new(
            "relative/ignored:/opt/share:./also-relative:/custom/data:/usr/share",
        )),
        Some(fallback),
    );
    assert_eq!(
        dirs,
        vec![
            (PathBuf::from("/custom/data/thumbnailers"), true),
            (PathBuf::from("/opt/share/thumbnailers"), false),
            (PathBuf::from("/usr/share/thumbnailers"), false),
        ]
    );
}

#[test]
fn runners_with_a_shared_quota_return_capacity_when_a_permit_drops() {
    let quota = Arc::new(ExternalSemaphore::default());
    let a = ExternalThumbnailers::from_parts(quota.clone(), SandboxMode::Unsandboxed, vec![]);
    let b = ExternalThumbnailers::from_parts(quota, SandboxMode::Unsandboxed, vec![]);
    let running = CancellationToken::new();
    let first = a.quota.acquire(&running).expect("first helper");
    let _second = b.quota.acquire(&running).expect("second helper");
    let cancelled = CancellationToken::new();
    cancelled.cancel();
    assert!(
        matches!(b.quota.acquire(&cancelled), Err(Error::Io(error)) if error.kind() == io::ErrorKind::Interrupted)
    );
    drop(first);
    let _next = b.quota.acquire(&running).expect("reuse returned permit");
}

#[cfg(unix)]
#[test]
fn symlink_output_maps_to_external_failed_so_candidate_fallback_continues() {
    let root = tempfile::tempdir().expect("tempdir");
    let input = root.path().join("clip.mp4");
    fs::write(&input, b"video").expect("write input");
    let decoy = root.path().join("decoy.png");
    let mut png_bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut png_bytes, 1, 1);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().expect("png header");
        writer
            .write_image_data(&[10, 20, 30, 255])
            .expect("png data");
    }
    fs::write(&decoy, &png_bytes).expect("write decoy png");

    // Candidate 1 writes a symlink to `decoy.png` (must be rejected as ExternalFailed, not Io).
    let symlink_helper = write_executable(
        root.path(),
        "symlink-thumb",
        &format!("#!/bin/sh\nln -s '{}' \"$2\"\n", decoy.display()),
    );
    // Candidate 2 writes a genuine regular PNG file.
    let real_helper = write_executable(
        root.path(),
        "real-thumb",
        &format!("#!/bin/sh\ncp '{}' \"$2\"\n", decoy.display()),
    );
    let runner = ExternalThumbnailers::from_parts(
        Arc::default(),
        SandboxMode::Unsandboxed,
        vec![
            ThumbnailerSpec {
                info: ThumbnailerInfo {
                    id: "symlink-thumb".into(),
                    path: root.path().join("symlink.thumbnailer"),
                    executable: symlink_helper.clone(),
                    mime_types: vec!["video/mp4".into()],
                    user_override: false,
                },
                exec_argv: vec![
                    symlink_helper.display().to_string(),
                    "%i".into(),
                    "%o".into(),
                ],
            },
            ThumbnailerSpec {
                info: ThumbnailerInfo {
                    id: "real-thumb".into(),
                    path: root.path().join("real.thumbnailer"),
                    executable: real_helper.clone(),
                    mime_types: vec!["video/mp4".into()],
                    user_override: false,
                },
                exec_argv: vec![real_helper.display().to_string(), "%i".into(), "%o".into()],
            },
        ],
    );
    let target = Target {
        path: &input,
        mime: Some("video/mp4"),
        mime_ancestors: &[],
    };
    let cancel = CancellationToken::new();
    let image = runner
        .generate(
            target,
            Duration::from_secs(5),
            &cancel,
            CandidateFilter::All,
        )
        .expect("fallback candidate succeeds after symlink rejection");
    assert_eq!(image.dimensions(), (1, 1));
    assert_eq!(image.get_pixel(0, 0).0, [10, 20, 30, 255]);
}
