//! Moving every calculation to another folder.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::Path;

use super::Library;
use crate::files;
use crate::id::CalculationId;
use crate::naming;
use crate::state;

impl Library {
    /// Moves every calculation into `target` (created if need be) and
    /// returns the library there. A clash in `target` gets a numbered name
    /// such as `Name 2.txt`. The moved calculations go on
    /// top of any already there, in their order, and the one open last
    /// stays open.
    ///
    /// # Errors
    /// On an error part way, what moved stays moved and is listed in
    /// `target`, the rest stays put, and the error is returned; open either
    /// folder again to carry on.
    pub fn move_into(mut self, target: &Path) -> io::Result<Library> {
        fs::create_dir_all(target)?;
        if state::key(target) == self.key {
            return Ok(self);
        }
        files::calculations(&self.folder)?;
        self.rescan();
        let mut destination = Library::open(target, &self.state_dir);
        let (moved, failure) = self.move_files(target, &destination);

        let last_open = self.last_open.as_ref().and_then(|last| {
            moved
                .iter()
                .find(|(old, _)| old == last)
                .map(|(_, new)| new.clone())
        });
        let arrived = state::Folder {
            order: moved.iter().map(|(_, new)| new.clone()).collect(),
            last_open,
        };
        destination.adopt(&arrived);
        if arrived.last_open.is_some() {
            destination.last_open = arrived.last_open.clone();
        }
        for (old, new) in &moved {
            destination.remember_move(&mut self, old, new);
        }
        destination.persist();
        self.leave(&moved);

        failure.map_or(Ok(destination), Err)
    }

    /// Transfers the save baseline and last report for `old` in `source` to
    /// `new`. Keeps the old stamp until a destination read confirms the
    /// moved text, so an edit during the move still triggers a rescan.
    fn remember_move(&mut self, source: &mut Self, old: &CalculationId, new: &CalculationId) {
        let reported = source.reported.remove(old);
        let source_stamp = source.stamps.remove(old);
        if let Some(text) = source.known.remove(old) {
            let expected = reported.as_ref().unwrap_or(&text);
            let stamp = source_stamp.and_then(|previous| {
                files::read(&self.folder.join(new.as_str()))
                    .ok()
                    .filter(|(on_disk, _)| on_disk == expected)
                    .map_or(Some(previous), |(_, stamp)| stamp)
            });
            self.remember(new, text, stamp);
        }
        if let Some(reported) = reported {
            self.reported.insert(new.clone(), reported);
        }
    }

    /// Moves the files one by one, stopping at the first error. Returns
    /// each moved file's old and new name, and the error.
    fn move_files(
        &self,
        target: &Path,
        destination: &Library,
    ) -> (Vec<(CalculationId, CalculationId)>, Option<io::Error>) {
        let mut taken = destination.taken();
        let mut moved = Vec::new();
        for id in &self.order {
            let source = self.folder.join(id.as_str());
            match naming::install(id.stem(), &mut taken, naming::numbered, |new| {
                files::move_file(&source, &target.join(new.as_str()))
            }) {
                Ok((new, ())) => moved.push((id.clone(), new)),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    if let Err(error) = files::calculations(&self.folder) {
                        return (moved, Some(error));
                    }
                    tracing::warn!(%id, "a calculation vanished before it could move");
                }
                Err(error) => {
                    tracing::error!(%error, %id, target = %target.display(), "couldn't move a calculation");
                    return (moved, Some(error));
                }
            }
        }
        (moved, None)
    }

    /// Drops `moved` calculations from the source library and its local metadata,
    /// removing the folder's metadata entry once it is empty.
    fn leave(&mut self, moved: &[(CalculationId, CalculationId)]) {
        let moved: HashSet<_> = moved.iter().map(|(old, _)| old).collect();
        self.order.retain(|id| !moved.contains(id));
        self.last_open = self
            .last_open
            .take()
            .filter(|last| self.order.contains(last));
        if self.order.is_empty() && self.state_readable {
            state::forget(&self.state_dir, &self.key);
        } else {
            self.persist();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_destination_edit_during_relocation_is_reported() {
        let root = tempfile::tempdir().unwrap();
        let state = root.path().join("state");
        let mut source = Library::open(&root.path().join("source"), &state);
        let id = source.create("Rent").unwrap();
        let mut destination = Library::open(&root.path().join("target"), &state);
        let path = destination.folder().join(id.as_str());
        files::move_file(&source.folder().join(id.as_str()), &path).unwrap();
        destination.order.push(id.clone());
        fs::write(&path, "edited after move").unwrap();

        destination.remember_move(&mut source, &id, &id);

        assert_eq!(destination.rescan().modified, [id]);
    }
}
