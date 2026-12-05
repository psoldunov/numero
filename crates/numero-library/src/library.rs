//! The calculations in one folder, in order, and what the library last saw
//! of each.

mod edit;
mod relocate;
mod rescan;

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::Entry;
use crate::files;
use crate::id::CalculationId;
use crate::migrate;
use crate::state;

/// The calculations in one folder.
///
/// It holds the order of the list (newest first), the calculation open
/// last, and, per file, the text it last read or wrote: what it "knows".
/// A file whose text on disk differs from what it knows was changed by
/// someone else, and [`Library::rescan`] and [`Library::save`] act on that.
pub struct Library {
    folder: PathBuf,
    state_dir: PathBuf,
    /// The folder's key in the metadata file.
    key: String,
    /// Newest first.
    order: Vec<CalculationId>,
    last_open: Option<CalculationId>,
    /// The text last read from or written to each file.
    known: HashMap<CalculationId, String>,
    /// The last successfully read file stamp for each calculation.
    stamps: HashMap<CalculationId, files::Stamp>,
    /// The text on disk last reported as modified, so it's reported once.
    reported: HashMap<CalculationId, String>,
}

impl fmt::Debug for Library {
    /// Writes the library paths and list state to the formatter.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Library")
            .field("folder", &self.folder)
            .field("state_dir", &self.state_dir)
            .field("order", &self.order)
            .field("last_open", &self.last_open)
            .finish_non_exhaustive()
    }
}

impl Library {
    /// The library in `folder`, keeping its order in `state_dir`. Creates
    /// the folder, converts a legacy layout found in it once, and squares
    /// the order with the files.
    pub fn open(folder: &Path, state_dir: &Path) -> Self {
        if let Err(error) = fs::create_dir_all(folder) {
            tracing::error!(%error, folder = %folder.display(), "couldn't create the calculations folder");
        }
        let key = state::key(folder);
        let stored = state::load(state_dir, &key);
        let mut library = Self {
            folder: folder.to_owned(),
            state_dir: state_dir.to_owned(),
            key,
            order: stored.order,
            last_open: stored.last_open,
            known: HashMap::new(),
            reported: HashMap::new(),
            stamps: HashMap::new(),
        };
        let migrated = migrate::run(folder, state_dir);
        if let Some(migrated) = &migrated {
            library.adopt(migrated);
        }
        match files::calculations(folder) {
            Ok(on_disk) => {
                let (added, removed) = library.reconcile(on_disk);
                if migrated.is_some() || !added.is_empty() || !removed.is_empty() {
                    library.persist();
                }
                library.remember_all();
            }
            Err(error) => {
                tracing::warn!(%error, folder = %folder.display(), "couldn't list the calculations")
            }
        }
        library
    }

    /// Returns the folder that holds the library files.
    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// The calculation to open at start, and its text: the one open last,
    /// else the newest, else a new one holding `welcome`.
    ///
    /// # Errors
    /// Returns an error if no file can be read and creating the welcome calculation fails.
    pub fn open_last(&mut self, welcome: &str) -> io::Result<(CalculationId, String)> {
        let candidates: Vec<CalculationId> = self
            .last_open
            .iter()
            .chain(self.order.iter())
            .cloned()
            .collect();
        for id in candidates {
            match self.load(&id) {
                Ok(text) => {
                    self.set_last_open(&id);
                    return Ok((id, text));
                }
                Err(error) => tracing::error!(%error, %id, "couldn't read a calculation"),
            }
        }
        let id = self.create(welcome)?;
        Ok((id, welcome.to_owned()))
    }

    /// Remembers `id` as the open calculation, for the next start.
    pub fn set_last_open(&mut self, id: &CalculationId) {
        if self.last_open.as_ref() != Some(id) {
            if let Some(previous) = self.last_open.replace(id.clone())
                && !self.order.contains(&previous)
            {
                self.forget(&previous);
            }
            self.persist();
        }
    }

    /// Every calculation, newest first, with its text as it is on disk.
    /// Files that can't be read are left out.
    pub fn entries(&self) -> Vec<Entry> {
        self.order
            .iter()
            .filter_map(|id| {
                let (text, _) = files::read(&self.folder.join(id.as_str()))
                    .inspect_err(|error| tracing::warn!(%error, %id, "couldn't read a calculation"))
                    .ok()?;
                Some(Entry::new(id.clone(), text))
            })
            .collect()
    }

    /// The calculation `id` as the list shows it, read from disk. What was
    /// read becomes what the library knows of it, so that [`Library::rescan`]
    /// also reports a later change back. The one open last is only read:
    /// what is known of it is what [`Library::save`] checks unsaved edits
    /// against.
    ///
    /// # Errors
    /// Returns an error when the calculation is missing or cannot be read as UTF-8.
    pub fn entry(&mut self, id: &CalculationId) -> io::Result<Entry> {
        let (text, stamp) = files::read(&self.folder.join(id.as_str()))?;
        if self.last_open.as_ref() != Some(id) {
            self.remember(id, text.clone(), stamp);
        }
        Ok(Entry::new(id.clone(), text))
    }

    /// Returns the calculation IDs in list order, newest first.
    pub fn ids(&self) -> &[CalculationId] {
        &self.order
    }

    /// Returns whether the list contains no calculations.
    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }

    /// Puts `stored`'s calculations on top, in its order, and takes its
    /// last-open unless one is set already.
    fn adopt(&mut self, stored: &state::Folder) {
        let incoming: HashSet<&CalculationId> = stored.order.iter().collect();
        self.order = stored
            .order
            .iter()
            .cloned()
            .chain(
                self.order
                    .iter()
                    .filter(|id| !incoming.contains(id))
                    .cloned(),
            )
            .collect();
        if self.last_open.is_none() {
            self.last_open.clone_from(&stored.last_open);
        }
    }

    /// Squares the order with the folder: drops names whose file is gone
    /// (and repeats), and puts files it doesn't list on top, newest first.
    /// Uses the successful listing and returns what it added and removed.
    fn reconcile(
        &mut self,
        mut on_disk: Vec<files::OnDisk>,
    ) -> (Vec<CalculationId>, Vec<CalculationId>) {
        let present: HashSet<CalculationId> = on_disk.iter().map(|file| file.id.clone()).collect();
        let mut seen = HashSet::new();
        let (kept, removed): (Vec<CalculationId>, Vec<CalculationId>) = self
            .order
            .iter()
            .filter(|id| seen.insert((*id).clone()))
            .cloned()
            .partition(|id| present.contains(id));
        on_disk.retain(|file| !seen.contains(&file.id));
        on_disk.sort_by(|a, b| {
            b.stamp
                .map(|stamp| stamp.modified)
                .cmp(&a.stamp.map(|stamp| stamp.modified))
                .then_with(|| a.id.as_str().cmp(b.id.as_str()))
        });
        let added: Vec<CalculationId> = on_disk.into_iter().map(|file| file.id).collect();
        self.order = added.iter().cloned().chain(kept).collect();
        (added, removed)
    }

    /// Reads every listed file into what the library knows.
    fn remember_all(&mut self) {
        for id in &self.order {
            match files::read(&self.folder.join(id.as_str())) {
                Ok((text, stamp)) => {
                    self.known.insert(id.clone(), text);
                    self.stamps.extend(stamp.map(|value| (id.clone(), value)));
                }
                Err(error) => tracing::warn!(%error, %id, "couldn't read a calculation"),
            }
        }
    }

    /// Records `text` as what the library knows of `id`.
    fn remember(&mut self, id: &CalculationId, text: String, stamp: Option<files::Stamp>) {
        self.stamps.remove(id);
        self.stamps.extend(stamp.map(|value| (id.clone(), value)));
        self.reported.remove(id);
        self.known.insert(id.clone(), text);
    }

    /// Discards the saved baseline, stamp and last report for the ID.
    fn forget(&mut self, id: &CalculationId) {
        self.stamps.remove(id);
        self.known.remove(id);
        self.reported.remove(id);
    }

    /// Saves the current list order and last-open ID to local state.
    fn persist(&self) {
        let folder = state::Folder {
            order: self.order.clone(),
            last_open: self.last_open.clone(),
        };
        state::store(&self.state_dir, &self.key, &folder);
    }
}
