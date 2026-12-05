#![allow(dead_code)]
#![allow(clippy::unwrap_used)]

use std::fs;
use std::path::{Path, PathBuf};

use numero_library::{CalculationId, Library};
use tempfile::TempDir;

/// A calculations folder and a state directory, both temporary.
pub struct Setup {
    root: TempDir,
}

impl Setup {
    /// Creates a temporary root for the test library and local state.
    ///
    /// # Panics
    /// Panics if the temporary directory cannot be created.
    pub fn new() -> Self {
        Self {
            root: tempfile::tempdir().unwrap(),
        }
    }

    /// Returns the calculations path under the temporary root.
    pub fn folder(&self) -> PathBuf {
        self.root.path().join("Calculations")
    }

    /// Returns the state directory path under the temporary root.
    pub fn state(&self) -> PathBuf {
        self.root.path().join("state")
    }

    /// Opens the test library and returns it.
    pub fn open(&self) -> Library {
        Library::open(&self.folder(), &self.state())
    }

    /// Writes a file into the folder the way sync or another app would.
    pub fn write_external(&self, name: &str, text: &str) {
        fs::create_dir_all(self.folder()).unwrap();
        fs::write(self.folder().join(name), text).unwrap();
    }

    /// Returns the UTF-8 text of the named calculation.
    ///
    /// # Panics
    /// Panics if the file cannot be read.
    pub fn read(&self, name: &str) -> String {
        fs::read_to_string(self.folder().join(name)).unwrap()
    }

    /// Returns all names in this fixture's calculations folder, sorted.
    ///
    /// # Panics
    /// Panics if the calculations folder cannot be listed or contains a non-UTF-8 name.
    pub fn listing(&self) -> Vec<String> {
        listing(&self.folder())
    }
}

/// Returns all names in the supplied test folder, sorted.
///
/// # Panics
/// Panics if the directory cannot be listed or a name is invalid UTF-8.
pub fn listing(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

/// Returns a calculation ID for the supplied test filename.
///
/// # Panics
/// Panics if the filename is invalid.
pub fn id(name: &str) -> CalculationId {
    CalculationId::try_from(name).unwrap()
}

/// Returns the filenames of the readable entries of the supplied library in list order.
pub fn ids(library: &Library) -> Vec<String> {
    library
        .entries()
        .into_iter()
        .map(|entry| entry.id.to_string())
        .collect()
}
