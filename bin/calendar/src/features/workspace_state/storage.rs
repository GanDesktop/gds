//! vdir repository bootstrap, fixture seeding, and standalone demo workspace population.

mod demo_seed;

use std::path::{Path, PathBuf};

use chrono::NaiveDate;

use crate::entities::{
    CalendarCollection, CalendarColor, CalendarId, CalendarStore, ChangeSet, IcsDocument,
    PaletteRole, ResourceRef, VdirRepository,
};

/// Default anchor date for the bundled December 2026 demo dataset.
pub const DEMO_TODAY: NaiveDate = match NaiveDate::from_ymd_opt(2026, 12, 13) {
    Some(date) => date,
    None => NaiveDate::MIN,
};

pub fn default_vdir_root() -> PathBuf {
    directories::ProjectDirs::from("io.github", "GanDesktop", "gds")
        .map(|dirs| dirs.data_dir().join("calendar/collections"))
        .unwrap_or_else(|| PathBuf::from("/tmp/gds-calendar-vdir"))
}

pub fn bundled_fixtures_vdir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("bin/calendar/fixtures/vdir")
}

/// Opens a vdir repository and returns the loaded `CalendarStore` plus any warnings.
///
/// When `demo_seed` is `true`, an empty directory is seeded from the bundled December 2026 demo
/// fixtures. When `false`, an empty directory receives a single clean writable `"personal"`
/// collection.
///
/// # Errors
/// Returns an error if the vdir directory cannot be created or read.
pub fn open_vdir(
    vdir_root: PathBuf,
    demo_seed: bool,
) -> anyhow::Result<(VdirRepository, CalendarStore, Vec<String>)> {
    let mut repo = VdirRepository::new(vdir_root);
    if demo_seed {
        let fixtures = bundled_fixtures_vdir();
        if fixtures.is_dir() {
            let _ = repo.seed_from(&fixtures)?;
        }
    }
    let loaded = repo.load()?;
    if !loaded.store.collections().is_empty() {
        return Ok((repo, loaded.store, loaded.warnings));
    }

    if !demo_seed {
        let mut store = loaded.store;
        let mut warnings = loaded.warnings;
        let personal = CalendarCollection::local(
            CalendarId::slugify("personal"),
            "Personal",
            CalendarColor::from(PaletteRole::Blue),
        );
        if let Err(err) = repo.save_collection(&personal) {
            warnings.push(format!("Could not save collection {}: {err}", personal.id));
        }
        store.upsert_collection(personal);
        return Ok((repo, store, warnings));
    }

    // Fallback when running before fixtures/vdir is present on disk: seed a realistic
    // December 2026 workspace directly into the vdir repository through the public store API.
    let store = demo_seed::build_demo_store();
    let mut warnings = loaded.warnings;
    for collection in store.collections() {
        if let Err(err) = repo.save_collection(collection) {
            warnings.push(format!(
                "Could not save collection {}: {err}",
                collection.id
            ));
        }
    }
    let mut changes = ChangeSet::default();
    for event in store.events() {
        if !event.is_override() {
            changes.upserts.push(ResourceRef {
                calendar_id: event.calendar_id.clone(),
                uid: event.uid.clone(),
            });
        }
    }
    if let Err(err) = repo.persist(&store, &changes) {
        warnings.push(format!("Could not persist seeded demo store: {err}"));
    }
    Ok((repo, store, warnings))
}

/// Loads an external `.ics` file from disk into an [`IcsDocument`].
///
/// # Errors
/// Returns an error if reading or parsing the `.ics` file fails.
pub fn load_ics_file(path: &Path, target: &CalendarId) -> anyhow::Result<IcsDocument> {
    let bytes = std::fs::read(path)?;
    Ok(IcsDocument::parse(&bytes, target)?)
}

/// Writes an exported `.ics` payload into the system temp directory and returns the destination path.
///
/// # Errors
/// Returns an error if writing the file fails.
pub fn export_ics_to_temp(file_name: &str, ics: &str) -> std::io::Result<PathBuf> {
    let dest = std::env::temp_dir().join(file_name);
    std::fs::write(&dest, ics)?;
    Ok(dest)
}
