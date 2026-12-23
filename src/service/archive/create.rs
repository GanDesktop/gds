//! Atomic archive creation for ZIP, TAR (+gz/bz2/xz/zst), and 7z formats.

use std::{
    fmt,
    fs::{self, File},
    io::{BufWriter, ErrorKind, Read, Write},
    num::NonZeroU64,
    path::{Component, Path, PathBuf},
};

use bzip2::{Compression as BzCompression, write::BzEncoder};
use flate2::{Compression as GzCompression, write::GzEncoder};
use lzma_rust2::{XzOptions, XzWriter, XzWriterMt};
use sevenz_rust2::{
    ArchiveEntry, ArchiveWriter, EncoderConfiguration, EncoderMethod, Password,
    encoder_options::{AesEncoderOptions, EncoderOptions, Lzma2Options},
};
use tempfile::NamedTempFile;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use walkdir::WalkDir;
use zip::{AesMode, CompressionMethod, ZipWriter, write::SimpleFileOptions};
use zstd::stream::write::Encoder as ZstdEncoder;

use super::{
    error::Error,
    extract::Progress,
    format::{CompressionLevel, WriteFormat},
    read::check_cancelled,
};

const COPY_BUF_BYTES: usize = 64 * 1024;
const ZIP64_TOTAL_BYTES_THRESHOLD: u64 = 3_500_000_000;
const ZIP64_ENTRY_COUNT_THRESHOLD: usize = 60_000;
const MAX_COMPRESSION_THREADS: usize = 8;

/// Returns whether a ZIP entry should enable ZIP64 headers based on item size,
/// aggregate uncompressed size (margin below 4 GiB), or entry count (margin below 65,535).
pub(super) fn should_use_zip64(
    item_size: u64,
    total_uncompressed: u64,
    entry_count: usize,
) -> bool {
    item_size > u32::MAX as u64
        || total_uncompressed > ZIP64_TOTAL_BYTES_THRESHOLD
        || entry_count > ZIP64_ENTRY_COUNT_THRESHOLD
}

/// Computes a bounded worker thread count, reserving one core for UI responsiveness.
pub(super) fn compression_worker_threads(parallelism: usize) -> u32 {
    u32::try_from(
        parallelism
            .saturating_sub(1)
            .clamp(1, MAX_COMPRESSION_THREADS),
    )
    .unwrap_or(1)
}

fn default_compression_threads() -> u32 {
    let parallelism = std::thread::available_parallelism()
        .map(std::num::NonZeroUsize::get)
        .unwrap_or(1);
    compression_worker_threads(parallelism)
}

/// Configuration for creating a new archive via [`create_archive`].
#[derive(Clone)]
pub struct CreateOptions {
    pub format: WriteFormat,
    pub level: CompressionLevel,
    pub password: Option<String>,
    pub encrypt_filenames: bool,
}

impl fmt::Debug for CreateOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CreateOptions")
            .field("format", &self.format)
            .field("level", &self.level)
            .field("password", &self.password.as_ref().map(|_| "[REDACTED]"))
            .field("encrypt_filenames", &self.encrypt_filenames)
            .finish()
    }
}

impl Default for CreateOptions {
    fn default() -> Self {
        Self {
            format: WriteFormat::Zip,
            level: CompressionLevel::Normal,
            password: None,
            encrypt_filenames: false,
        }
    }
}

/// Summary returned after an archive is atomically persisted to disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CreateReport {
    pub destination: PathBuf,
    pub entries_written: usize,
    pub bytes_written: u64,
}

enum SourceEntryKind {
    Directory,
    File,
    Symlink { target: PathBuf },
}

struct SourceItem {
    disk_path: PathBuf,
    archive_name: String,
    kind: SourceEntryKind,
    size: u64,
}

struct WriteStats<'a> {
    entries_done: usize,
    entries_total: usize,
    bytes_done: u64,
    bytes_total: u64,
    cancel: &'a CancellationToken,
    progress: Option<&'a watch::Sender<Progress>>,
}

impl WriteStats<'_> {
    fn emit(&self, current_item: Option<String>) {
        if let Some(tx) = self.progress {
            tx.send_replace(Progress {
                entries_done: self.entries_done,
                entries_total: self.entries_total,
                bytes_done: self.bytes_done,
                bytes_total: Some(self.bytes_total),
                current_item,
            });
        }
    }
}

/// Atomically creates an archive at `destination` containing `sources`.
///
/// Writes to a hidden temporary file in `destination.parent()`, renames it into
/// place only after flushing and finishing cleanly, and removes the temp file
/// on any error or cancellation.
///
/// # Errors
/// Returns an error if encryption is requested for an unsupported format,
/// `destination` lies inside a source directory, any source cannot be read,
/// encoding fails, or `cancel` is triggered.
pub fn create_archive(
    sources: &[PathBuf],
    destination: &Path,
    options: &CreateOptions,
    cancel: &CancellationToken,
    progress: Option<&watch::Sender<Progress>>,
) -> Result<CreateReport, Error> {
    check_cancelled(cancel)?;
    let has_password = options.password.as_deref().is_some_and(|p| !p.is_empty());
    if has_password && !options.format.supports_encryption() {
        return Err(Error::UnsupportedFormat(format!(
            "encryption is not supported for {}",
            options.format.extension()
        )));
    }

    let dest_parent = match destination.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    let dest_abs = canonical_destination(destination, dest_parent)?;
    let items = collect_sources(sources, destination, &dest_abs, cancel)?;
    fs::create_dir_all(dest_parent)?;
    let bytes_total = items.iter().map(|item| item.size).sum();

    let mut temp = tempfile::Builder::new()
        .prefix(".gds-archive-")
        .suffix(".tmp")
        .tempfile_in(dest_parent)?;

    let mut stats = WriteStats {
        entries_done: 0,
        entries_total: items.len(),
        bytes_done: 0,
        bytes_total,
        cancel,
        progress,
    };

    match options.format {
        WriteFormat::Zip => {
            write_zip(&mut temp, &items, options, &mut stats)?;
        }
        WriteFormat::Tar
        | WriteFormat::TarGz
        | WriteFormat::TarBz2
        | WriteFormat::TarXz
        | WriteFormat::TarZst => {
            if let Err(err) =
                write_tar(&mut temp, &items, options.format, options.level, &mut stats)
            {
                return Err(if cancel.is_cancelled() {
                    Error::Cancelled
                } else {
                    err
                });
            }
        }
        WriteFormat::SevenZ => {
            if let Err(err) = write_sevenz(&mut temp, &items, options, &mut stats) {
                return Err(if cancel.is_cancelled() {
                    Error::Cancelled
                } else {
                    err
                });
            }
        }
    }

    check_cancelled(cancel)?;
    temp.as_file_mut().flush()?;
    let _ = temp.as_file().sync_all();
    temp.persist(destination)
        .map_err(|err| Error::Io(err.error))?;

    Ok(CreateReport {
        destination: destination.to_path_buf(),
        entries_written: stats.entries_done,
        bytes_written: stats.bytes_done,
    })
}

fn canonical_path_allow_missing(path: &Path) -> Result<PathBuf, Error> {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };
    let mut resolved = PathBuf::new();
    let mut missing = false;
    for comp in abs.components() {
        match comp {
            Component::Prefix(prefix) => resolved.push(prefix.as_os_str()),
            Component::RootDir => resolved.push(comp.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if missing {
                    resolved.pop();
                } else {
                    let next = resolved.join(comp.as_os_str());
                    match fs::symlink_metadata(&next) {
                        Ok(_) => resolved = fs::canonicalize(&next)?,
                        Err(err) if err.kind() == ErrorKind::NotFound => {
                            missing = true;
                            resolved.pop();
                        }
                        Err(err) => return Err(Error::Io(err)),
                    }
                }
            }
            Component::Normal(name) => {
                let next = resolved.join(name);
                if missing {
                    resolved = next;
                } else {
                    match fs::symlink_metadata(&next) {
                        Ok(_) => resolved = fs::canonicalize(&next)?,
                        Err(err) if err.kind() == ErrorKind::NotFound => {
                            missing = true;
                            resolved = next;
                        }
                        Err(err) => return Err(Error::Io(err)),
                    }
                }
            }
        }
    }
    Ok(resolved)
}

fn canonical_destination(destination: &Path, dest_parent: &Path) -> Result<PathBuf, Error> {
    let file_name = destination
        .file_name()
        .ok_or_else(|| Error::InvalidAddress(destination.display().to_string()))?;
    let parent_canon = canonical_path_allow_missing(dest_parent)?;
    Ok(parent_canon.join(file_name))
}

fn collect_sources(
    sources: &[PathBuf],
    destination: &Path,
    dest_abs: &Path,
    cancel: &CancellationToken,
) -> Result<Vec<SourceItem>, Error> {
    let mut items = Vec::new();
    for source in sources {
        check_cancelled(cancel)?;
        let src_meta = fs::symlink_metadata(source)?;
        let src_canon = if src_meta.file_type().is_symlink() {
            source.clone()
        } else {
            fs::canonicalize(source)?
        };
        if !src_meta.file_type().is_symlink() && dest_abs.starts_with(&src_canon) {
            return Err(Error::DestinationInsideSource {
                destination: destination.to_path_buf(),
                source_path: source.clone(),
            });
        }
        let root_name = source
            .file_name()
            .ok_or_else(|| Error::InvalidAddress(source.display().to_string()))?
            .to_string_lossy()
            .into_owned();
        for entry in WalkDir::new(source)
            .follow_links(false)
            .follow_root_links(false)
            .sort_by_file_name()
        {
            check_cancelled(cancel)?;
            let entry = entry.map_err(std::io::Error::from)?;
            let disk_path = entry.path();
            let archive_name = archive_entry_name(source, &root_name, disk_path)?;
            let file_type = entry.file_type();
            if file_type.is_symlink() {
                let target = fs::read_link(disk_path)?;
                items.push(SourceItem {
                    disk_path: disk_path.to_path_buf(),
                    archive_name,
                    kind: SourceEntryKind::Symlink { target },
                    size: 0,
                });
            } else if file_type.is_file() {
                let canon = fs::canonicalize(disk_path)?;
                if canon == dest_abs {
                    return Err(Error::DestinationInsideSource {
                        destination: destination.to_path_buf(),
                        source_path: disk_path.to_path_buf(),
                    });
                }
                let meta = entry.metadata().map_err(std::io::Error::from)?;
                items.push(SourceItem {
                    disk_path: disk_path.to_path_buf(),
                    archive_name,
                    kind: SourceEntryKind::File,
                    size: meta.len(),
                });
            } else if file_type.is_dir() {
                items.push(SourceItem {
                    disk_path: disk_path.to_path_buf(),
                    archive_name,
                    kind: SourceEntryKind::Directory,
                    size: 0,
                });
            }
        }
    }
    Ok(items)
}

fn archive_entry_name(source: &Path, root_name: &str, disk_path: &Path) -> Result<String, Error> {
    let relative = disk_path
        .strip_prefix(source)
        .map_err(|_| Error::InvalidAddress(disk_path.display().to_string()))?;
    let mut archive_name = root_name.to_owned();
    for component in relative.components() {
        if let Component::Normal(part) = component {
            archive_name.push('/');
            archive_name.push_str(&part.to_string_lossy());
        }
    }
    Ok(archive_name)
}

fn write_zip(
    temp: &mut NamedTempFile,
    items: &[SourceItem],
    options: &CreateOptions,
    stats: &mut WriteStats<'_>,
) -> Result<(), Error> {
    let mut writer = ZipWriter::new(BufWriter::with_capacity(COPY_BUF_BYTES, temp.as_file_mut()));
    let zip_level = match options.level {
        CompressionLevel::Fast => 1,
        CompressionLevel::Normal => 6,
        CompressionLevel::Maximum => 9,
    };
    let password = options.password.as_deref().filter(|p| !p.is_empty());
    let total_uncompressed = items
        .iter()
        .map(|item| item.size)
        .fold(0u64, u64::saturating_add);
    let entry_count = items.len();

    for item in items {
        check_cancelled(stats.cancel)?;
        let base_opts = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .compression_level(Some(zip_level))
            .large_file(should_use_zip64(item.size, total_uncompressed, entry_count));
        match &item.kind {
            SourceEntryKind::Directory => {
                let dir_name = format!("{}/", item.archive_name.trim_end_matches('/'));
                let opts = apply_unix_perm(base_opts, &item.disk_path);
                writer
                    .add_directory(dir_name, opts)
                    .map_err(|err| Error::InvalidArchive(err.to_string()))?;
            }
            SourceEntryKind::Symlink { target } => {
                let opts = apply_unix_perm(base_opts, &item.disk_path);
                writer
                    .add_symlink(&item.archive_name, target.to_string_lossy(), opts)
                    .map_err(|err| Error::InvalidArchive(err.to_string()))?;
            }
            SourceEntryKind::File => {
                let mut opts = apply_unix_perm(base_opts, &item.disk_path);
                if let Some(pw) = password {
                    opts = opts.with_aes_encryption(AesMode::Aes256, pw);
                }
                writer
                    .start_file(&item.archive_name, opts)
                    .map_err(|err| Error::InvalidArchive(err.to_string()))?;
                let mut src = File::open(&item.disk_path)?;
                copy_stream(&mut src, &mut writer, stats, &item.archive_name)?;
            }
        }
        stats.entries_done += 1;
        stats.emit(Some(item.archive_name.clone()));
    }

    let mut inner = writer
        .finish()
        .map_err(|err| Error::InvalidArchive(err.to_string()))?;
    inner.flush()?;
    Ok(())
}

fn write_tar(
    temp: &mut NamedTempFile,
    items: &[SourceItem],
    format: WriteFormat,
    level: CompressionLevel,
    stats: &mut WriteStats<'_>,
) -> Result<(), Error> {
    let buffered = BufWriter::with_capacity(COPY_BUF_BYTES, temp.as_file_mut());
    match format {
        WriteFormat::Tar => {
            let mut builder = tar::Builder::new(buffered);
            append_tar_items(&mut builder, items, stats)?;
            let mut inner = builder.into_inner()?;
            inner.flush()?;
        }
        WriteFormat::TarGz => {
            let gz_level = match level {
                CompressionLevel::Fast => GzCompression::fast(),
                CompressionLevel::Normal => GzCompression::default(),
                CompressionLevel::Maximum => GzCompression::best(),
            };
            let encoder = GzEncoder::new(buffered, gz_level);
            let mut builder = tar::Builder::new(encoder);
            append_tar_items(&mut builder, items, stats)?;
            let encoder = builder.into_inner()?;
            let mut inner = encoder.finish()?;
            inner.flush()?;
        }
        WriteFormat::TarBz2 => {
            let bz_level = match level {
                CompressionLevel::Fast => BzCompression::fast(),
                CompressionLevel::Normal => BzCompression::default(),
                CompressionLevel::Maximum => BzCompression::best(),
            };
            let encoder = BzEncoder::new(buffered, bz_level);
            let mut builder = tar::Builder::new(encoder);
            append_tar_items(&mut builder, items, stats)?;
            let encoder = builder.into_inner()?;
            let mut inner = encoder.finish()?;
            inner.flush()?;
        }
        WriteFormat::TarXz => {
            let preset = match level {
                CompressionLevel::Fast => 1,
                CompressionLevel::Normal => 6,
                CompressionLevel::Maximum => 7,
            };
            let threads = default_compression_threads();
            if threads > 1 {
                let mut xz_opts = XzOptions::with_preset(preset);
                let block_size = u64::from(xz_opts.lzma_options.dict_size).max(1);
                xz_opts.set_block_size(NonZeroU64::new(block_size));
                let encoder = XzWriterMt::new(buffered, xz_opts, threads)?;
                let mut builder = tar::Builder::new(encoder);
                append_tar_items(&mut builder, items, stats)?;
                let encoder = builder.into_inner()?;
                let mut inner = encoder.finish()?;
                inner.flush()?;
            } else {
                let encoder = XzWriter::new(buffered, XzOptions::with_preset(preset))?;
                let mut builder = tar::Builder::new(encoder);
                append_tar_items(&mut builder, items, stats)?;
                let encoder = builder.into_inner()?;
                let mut inner = encoder.finish()?;
                inner.flush()?;
            }
        }
        WriteFormat::TarZst => {
            let zstd_level = match level {
                CompressionLevel::Fast => 1,
                CompressionLevel::Normal => 3,
                CompressionLevel::Maximum => 15,
            };
            let mut encoder = ZstdEncoder::new(buffered, zstd_level)?;
            let threads = default_compression_threads();
            if threads > 1 {
                encoder.multithread(threads)?;
            }
            let mut builder = tar::Builder::new(encoder);
            append_tar_items(&mut builder, items, stats)?;
            let encoder = builder.into_inner()?;
            let mut inner = encoder.finish()?;
            inner.flush()?;
        }
        other => {
            return Err(Error::UnsupportedFormat(format!(
                "expected tar format, got {}",
                other.extension()
            )));
        }
    }
    Ok(())
}

fn append_tar_items<W: Write>(
    builder: &mut tar::Builder<W>,
    items: &[SourceItem],
    stats: &mut WriteStats<'_>,
) -> Result<(), Error> {
    builder.follow_symlinks(false);
    for item in items {
        check_cancelled(stats.cancel)?;
        match &item.kind {
            SourceEntryKind::Directory => {
                builder.append_dir(&item.archive_name, &item.disk_path)?;
            }
            SourceEntryKind::Symlink { target } => {
                let mut header = tar::Header::new_gnu();
                header.set_entry_type(tar::EntryType::Symlink);
                header.set_size(0);
                header.set_mode(0o777);
                header.set_cksum();
                builder.append_link(&mut header, &item.archive_name, target)?;
            }
            SourceEntryKind::File => {
                let file = File::open(&item.disk_path)?;
                let meta = file.metadata()?;
                let mut header = tar::Header::new_gnu();
                header.set_metadata_in_mode(&meta, tar::HeaderMode::Complete);
                header.set_cksum();
                let mut reader = ProgressReader {
                    inner: file,
                    stats,
                    item_name: &item.archive_name,
                };
                builder.append_data(&mut header, &item.archive_name, &mut reader)?;
            }
        }
        stats.entries_done += 1;
        stats.emit(Some(item.archive_name.clone()));
    }
    Ok(())
}

fn write_sevenz(
    temp: &mut NamedTempFile,
    items: &[SourceItem],
    options: &CreateOptions,
    stats: &mut WriteStats<'_>,
) -> Result<(), Error> {
    let mut writer = ArchiveWriter::new(temp.as_file_mut())
        .map_err(|err| Error::InvalidArchive(err.to_string()))?;
    let lzma_level = match options.level {
        CompressionLevel::Fast => 1,
        CompressionLevel::Normal => 5,
        CompressionLevel::Maximum => 7,
    };
    let password = options.password.as_deref().filter(|p| !p.is_empty());
    let mut methods = Vec::new();
    if let Some(pw) = password {
        methods.push(EncoderConfiguration::with_options(
            EncoderMethod::AES256_SHA256.into(),
            EncoderOptions::Aes(AesEncoderOptions::new(Password::new(pw))),
        ));
    }
    methods.push(EncoderConfiguration::with_options(
        EncoderMethod::LZMA2.into(),
        EncoderOptions::Lzma2(Lzma2Options::from_level(lzma_level)),
    ));
    writer.set_content_methods(methods);
    writer.set_encrypt_header(password.is_some() && options.encrypt_filenames);

    for item in items {
        check_cancelled(stats.cancel)?;
        match &item.kind {
            SourceEntryKind::Directory => {
                let entry = ArchiveEntry::new_directory(&item.archive_name);
                writer
                    .push_archive_entry::<std::io::Empty>(entry, None)
                    .map_err(|err| Error::InvalidArchive(err.to_string()))?;
            }
            SourceEntryKind::File => {
                let entry = ArchiveEntry::from_path(&item.disk_path, item.archive_name.clone());
                let file = File::open(&item.disk_path)?;
                let reader = ProgressReader {
                    inner: file,
                    stats,
                    item_name: &item.archive_name,
                };
                writer
                    .push_archive_entry(entry, Some(reader))
                    .map_err(|err| Error::InvalidArchive(err.to_string()))?;
            }
            SourceEntryKind::Symlink { .. } => {
                // 7z creation via sevenz-rust2 does not expose POSIX symlink encoding.
                continue;
            }
        }
        stats.entries_done += 1;
        stats.emit(Some(item.archive_name.clone()));
    }

    writer
        .finish()
        .map_err(|err| Error::InvalidArchive(err.to_string()))?;
    Ok(())
}

struct ProgressReader<'a, 'b, R> {
    inner: R,
    stats: &'a mut WriteStats<'b>,
    item_name: &'a str,
}

impl<R: Read> Read for ProgressReader<'_, '_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.stats.cancel.is_cancelled() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "archive operation cancelled",
            ));
        }
        let n = self.inner.read(buf)?;
        if n > 0 {
            self.stats.bytes_done = self.stats.bytes_done.saturating_add(n as u64);
            self.stats.emit(Some(self.item_name.to_owned()));
        }
        Ok(n)
    }
}

fn copy_stream(
    reader: &mut dyn Read,
    writer: &mut dyn Write,
    stats: &mut WriteStats<'_>,
    item_name: &str,
) -> Result<(), Error> {
    let mut buf = [0u8; COPY_BUF_BYTES];
    loop {
        check_cancelled(stats.cancel)?;
        let n = reader.read(&mut buf)?;
        if n == 0 {
            return Ok(());
        }
        writer.write_all(&buf[..n])?;
        stats.bytes_done = stats.bytes_done.saturating_add(n as u64);
        stats.emit(Some(item_name.to_owned()));
    }
}

#[cfg(unix)]
fn apply_unix_perm(opts: SimpleFileOptions, path: &Path) -> SimpleFileOptions {
    use std::os::unix::fs::PermissionsExt as _;
    match fs::symlink_metadata(path) {
        Ok(meta) => opts.unix_permissions(meta.permissions().mode()),
        Err(_) => opts,
    }
}

#[cfg(not(unix))]
fn apply_unix_perm(opts: SimpleFileOptions, _path: &Path) -> SimpleFileOptions {
    opts
}
