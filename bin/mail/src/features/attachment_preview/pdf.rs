//! Poppler receives a single read-only document in a network-free mount namespace.
use super::Page;
use anyhow::{Context, Result, ensure};
use gds::service::task_manager::{Scope, process::ChildGuard};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

fn program(name: &str) -> Result<PathBuf> {
    env::split_paths(&env::var_os("PATH").unwrap_or_default())
        .find_map(|dir| {
            let path = dir.join(name);
            if dir.is_absolute() && path.is_file() {
                path.canonicalize().ok()
            } else {
                None
            }
        })
        .with_context(|| format!("{name} is required for sandboxed PDF previews"))
}

fn run(input: &Path, output: &Path, helper: &str, args: &[&str], scope: &Scope) -> Result<Vec<u8>> {
    let mut cmd = Command::new(program("bwrap")?);
    cmd.env_clear().args([
        "--unshare-all",
        "--die-with-parent",
        "--new-session",
        "--clearenv",
    ]);
    for path in ["/nix/store", "/usr", "/lib", "/lib64", "/etc/fonts"] {
        if Path::new(path).exists() {
            cmd.args(["--ro-bind", path, path]);
        }
    }
    cmd.args([
        "--dev",
        "/dev",
        "--proc",
        "/proc",
        "--tmpfs",
        "/tmp",
        "--ro-bind",
    ])
    .arg(input)
    .args([
        "/input.pdf",
        "--setenv",
        "HOME",
        "/tmp",
        "--setenv",
        "LANG",
        "C",
        "--setenv",
        "XDG_CACHE_HOME",
        "/tmp",
        "--",
    ])
    .arg(program("prlimit")?)
    .args([
        "--cpu=6",
        "--as=536870912",
        "--fsize=8388608",
        "--nofile=64",
        "--",
    ])
    .arg(program(helper)?)
    .args(args)
    .arg("/input.pdf")
    .stdin(Stdio::null())
    .stdout(fs::File::create(output)?)
    .stderr(Stdio::null());
    let status = ChildGuard::spawn_in_process_group(&mut cmd)?
        .wait(&scope.token(), Duration::from_secs(8))?;
    ensure!(
        status.success(),
        "Cannot preview this PDF (damaged, encrypted or sandbox unavailable)"
    );
    ensure!(
        fs::metadata(output)?.len() <= 8 * 1024 * 1024,
        "PDF preview exceeds output limit"
    );
    Ok(fs::read(output)?)
}

pub(super) fn render(bytes: &[u8], page: u32, scope: &Scope) -> Result<Page> {
    ensure!(
        bytes.starts_with(b"%PDF-"),
        "The attachment does not contain a PDF"
    );
    let temporary = tempfile::tempdir()?;
    let input = temporary.path().join("source.pdf");
    let output = temporary.path().join("preview");
    fs::write(&input, bytes)?;
    let info = run(&input, &output, "pdfinfo", &[], scope)?;
    let count = std::str::from_utf8(&info)?
        .lines()
        .find_map(|line| line.strip_prefix("Pages:")?.trim().parse::<u32>().ok())
        .context("PDF page count unavailable")?;
    ensure!((1..=count).contains(&page), "PDF page is out of range");
    let n = page.to_string();
    let png = run(
        &input,
        &output,
        "pdftoppm",
        &[
            "-f",
            &n,
            "-l",
            &n,
            "-singlefile",
            "-scale-to",
            "1280",
            "-png",
        ],
        scope,
    )?;
    ensure!(
        crate::entities::message::raster::inspect(&png).is_some(),
        "Could not decode the preview page"
    );
    Ok(Page {
        png,
        count,
        mime: "application/pdf".into(),
    })
}
