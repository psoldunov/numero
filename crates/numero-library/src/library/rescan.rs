//! Noticing what changed in the folder behind the library's back.

use super::Library;
use crate::Changes;
use crate::files;
use crate::id::CalculationId;

impl Library {
    /// Reports additions, removals and changes in text or readability in the
    /// folder. A failed listing leaves the previous list and all baselines intact.
    /// External text is reported once until it changes again or is accepted by
    /// [the editor's load operation](Library::load).
    pub fn rescan(&mut self) -> Changes {
        let listing = match files::calculations(&self.folder) {
            Ok(listing) => listing,
            Err(error) => {
                tracing::warn!(%error, folder = %self.folder.display(), "couldn't list the calculations");
                return Changes::default();
            }
        };
        let stamps: std::collections::HashMap<_, _> = listing
            .iter()
            .filter_map(|file| Some((file.id.clone(), file.stamp?)))
            .collect();
        let (added, removed) = self.reconcile(listing);
        for id in &removed {
            if Some(id) == self.last_open.as_ref() {
                self.stamps.remove(id);
                self.reported.remove(id);
            } else {
                self.forget(id);
            }
        }
        let order = self.order.clone();
        let modified = order
            .into_iter()
            .enumerate()
            .filter_map(|(position, id)| {
                let was_known = position >= added.len() || self.known.contains_key(&id);
                (self.changed_on_disk(&id, stamps.get(&id)) && was_known).then_some(id)
            })
            .collect();
        if !added.is_empty() || !removed.is_empty() {
            self.persist();
        }
        Changes {
            added,
            removed,
            modified,
        }
    }

    /// Returns whether the calculation at `id` changed in text or readability
    /// since the last report or baseline. Skips reading if `listed` matches.
    fn changed_on_disk(&mut self, id: &CalculationId, listed: Option<&files::Stamp>) -> bool {
        if listed.is_some() && listed == self.stamps.get(id) {
            return false;
        }
        let (on_disk, stamp) = match files::read(&self.folder.join(id.as_str())) {
            Ok(read) => read,
            Err(error) => {
                let was_readable = self.stamps.remove(id).is_some();
                self.reported.remove(id);
                tracing::warn!(%error, %id, "couldn't read a calculation");
                return was_readable;
            }
        };
        let was_unreadable = self.stamps.remove(id).is_none();
        self.stamps.extend(stamp.map(|value| (id.clone(), value)));
        match self.known.get(id) {
            None => {
                self.known.insert(id.clone(), on_disk);
                true
            }
            Some(known) if *known == on_disk => {
                let was_reported = self.reported.remove(id).is_some();
                was_unreadable || was_reported
            }
            Some(_) if self.reported.get(id) == Some(&on_disk) => false,
            Some(_) => {
                self.reported.insert(id.clone(), on_disk);
                true
            }
        }
    }
}
