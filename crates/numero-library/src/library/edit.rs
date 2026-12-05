//! Creating, saving, loading and deleting calculations.

use std::fs;
use std::io;

use super::Library;
use crate::Saved;
use crate::files;
use crate::id::CalculationId;
use crate::naming::{self, Taken};

impl Library {
    /// Adds a calculation holding `text`, named after its first line, at the
    /// top, and makes it the open one.
    ///
    /// # Errors
    /// Returns an error if no name is available or the calculation cannot be written.
    pub fn create(&mut self, text: &str) -> io::Result<CalculationId> {
        let (id, stamp) = files::create(
            &self.folder,
            &naming::stem_for(text),
            text,
            &mut self.taken(),
            naming::numbered,
        )?;
        self.remember(&id, text.to_owned(), stamp);
        self.order.insert(0, id.clone());
        self.set_last_open(&id);
        Ok(id)
    }

    /// Writes `text` to the calculation at `id` and returns the save outcome.
    /// A known file with different or unreadable contents is left in place.
    /// So is a file still reachable through an old name after a rescan.
    /// Edits go to a numbered conflict copy, which becomes the open calculation.
    /// A file gone from disk is written back. Where atomic exchange is
    /// available, a file changed between the read and exchange is preserved
    /// separately. Elsewhere, a plain rename replaces it.
    ///
    /// # Errors
    /// Returns an error if the calculation cannot be read, staged or saved.
    pub fn save(&mut self, id: &CalculationId, text: &str) -> io::Result<Saved> {
        let path = self.folder.join(id.as_str());
        let result = match files::read(&path) {
            Ok(_)
                if !self.order.contains(id)
                    && !files::names(&self.folder)
                        .iter()
                        .any(|name| name == id.as_str()) =>
            {
                return self.save_conflict(id, text);
            }
            Ok((on_disk, stamp)) if on_disk == text => Ok((stamp, None)),
            Ok((on_disk, _)) if self.known.get(id).is_some_and(|known| *known != on_disk) => {
                return self.save_conflict(id, text);
            }
            Ok((on_disk, _)) => files::replace(&self.folder, id, text, &on_disk),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                files::write_new(&self.folder, id, text).map(|stamp| (stamp, None))
            }
            Err(error) if self.known.contains_key(id) => {
                tracing::warn!(%error, %id, "couldn't read the calculation before saving");
                return self.save_conflict(id, text);
            }
            Err(error) => return Err(error),
        };
        let (stamp, recovery) = match result {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                return self.save_conflict(id, text);
            }
            result => result?,
        };
        if let Some(recovery) = recovery {
            self.keep_displaced(id, &recovery);
        }
        self.remember(id, text.to_owned(), stamp);
        if !self.order.contains(id) {
            self.order.insert(0, id.clone());
            self.persist();
        }
        Ok(Saved::Written)
    }

    /// Gives the file at the recovery path, displaced during a save of the
    /// given ID, a numbered conflict name. Keeps the recovery path on failure.
    fn keep_displaced(&self, id: &CalculationId, recovery: &std::path::Path) {
        let result = naming::install(id.stem(), &mut self.taken(), naming::conflict, |copy| {
            files::move_file(recovery, &self.folder.join(copy.as_str()))
        });
        match result {
            Ok((copy, ())) => {
                tracing::warn!(%id, %copy, "saved a file displaced during a calculation save");
                if let Some(parent) = recovery.parent() {
                    files::remove_staging_directory(parent);
                }
            }
            Err(error) => {
                tracing::error!(%error, %id, path = %recovery.display(), "kept the displaced file in its recovery folder")
            }
        }
    }

    /// The calculation's text on disk, which becomes what the library knows
    /// of it: a change [`Library::rescan`] reported is accepted.
    ///
    /// # Errors
    /// Returns an error when the calculation is missing or cannot be read as UTF-8.
    pub fn load(&mut self, id: &CalculationId) -> io::Result<String> {
        let (text, stamp) = files::read(&self.folder.join(id.as_str()))?;
        self.remember(id, text.clone(), stamp);
        if !self.order.contains(id) {
            self.order.insert(0, id.clone());
            self.persist();
        }
        Ok(text)
    }

    /// Removes the calculation's file and its place in the list.
    ///
    /// # Errors
    /// Returns an error when an existing file cannot be removed.
    pub fn delete(&mut self, id: &CalculationId) -> io::Result<()> {
        match fs::remove_file(self.folder.join(id.as_str())) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        self.forget(id);
        self.order.retain(|kept| kept != id);
        if self.last_open.as_ref() == Some(id) {
            self.last_open = None;
        }
        self.persist();
        Ok(())
    }

    /// Writes the given text beside the calculation, makes the copy current
    /// and returns its ID.
    ///
    /// # Errors
    /// Returns an error if the conflict copy cannot be written.
    fn save_conflict(&mut self, id: &CalculationId, text: &str) -> io::Result<Saved> {
        let (copy, stamp) = files::create(
            &self.folder,
            id.stem(),
            text,
            &mut self.taken(),
            naming::conflict,
        )?;
        self.remember(&copy, text.to_owned(), stamp);
        tracing::warn!(%id, %copy, "saved a calculation conflict copy");
        let position = self.order.iter().position(|kept| kept == id).unwrap_or(0);
        self.order.insert(position, copy.clone());
        self.set_last_open(&copy);
        Ok(Saved::Conflict { copy })
    }

    /// Every name in the folder and in the list.
    pub(super) fn taken(&self) -> Taken {
        let names = files::names(&self.folder);
        Taken::new(
            names
                .iter()
                .map(String::as_str)
                .chain(self.order.iter().map(CalculationId::as_str)),
        )
    }
}
