//! On-disk cache: a small versioned JSON file, written atomically.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use numero_engine::Rates;
use serde::{Deserialize, Serialize};

use crate::Error;

const VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
struct CacheFile {
    version: u32,
    fetched_at: Option<i64>,
    per_usd: HashMap<String, f64>,
}

/// `<cache dir>/numero/rates.json`, if the platform has a cache dir.
pub(super) fn cache_path() -> Option<PathBuf> {
    dirs::cache_dir().map(|dir| dir.join("numero").join("rates.json"))
}

/// Read rates from `path`. `None` on a missing, unreadable or corrupt file.
pub(super) fn load_cached_from(path: &Path) -> Option<Rates> {
    let bytes = std::fs::read(path).ok()?;
    let file: CacheFile = serde_json::from_slice(&bytes).ok()?;
    if file.version != VERSION {
        return None;
    }
    Some(Rates {
        per_usd: file.per_usd,
        fetched_at: file
            .fetched_at
            .and_then(|secs| DateTime::<Utc>::from_timestamp(secs, 0)),
    })
}

/// Write rates to `path`, creating parent dirs. Writes a sibling temp file
/// and renames it over the target so readers never see a partial file.
///
/// # Errors
///
/// Returns an I/O error if encoding `rates` or writing the cache fails.
pub(super) fn save_cache_to(path: &Path, rates: &Rates) -> Result<(), Error> {
    let file = CacheFile {
        version: VERSION,
        fetched_at: rates.fetched_at.map(|t| t.timestamp()),
        per_usd: rates.per_usd.clone(),
    };
    let json = serde_json::to_vec(&file).map_err(|e| Error::Io(e.into()))?;

    let dir = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(dir)?;
    let mut temporary = tempfile::NamedTempFile::new_in(dir)?;
    if let Err(error) = temporary.write_all(&json) {
        close_failed_temporary(temporary);
        return Err(error.into());
    }
    if let Err(error) = temporary.persist(path) {
        close_failed_temporary(error.file);
        return Err(error.error.into());
    }
    Ok(())
}

/// Attempts to remove a failed cache write's `temporary` file and logs cleanup failures.
fn close_failed_temporary(temporary: tempfile::NamedTempFile) {
    let path = temporary.path().to_owned();
    if let Err(error) = temporary.close()
        && error.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(%error, path = %path.display(), "couldn't remove a temporary file");
    }
}
