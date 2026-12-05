//! The Export menu: the calculation copied with its results or the results
//! alone, or saved to a file the user picks; File → Import, which reads a
//! text file into a new calculation; and the extensions folder.

use std::fs::{self, File, Permissions};
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use gpui::{App, ClipboardItem, Context, PathPromptOptions};

use super::Calculator;
use super::main_window::with_calculator;
use crate::export;

/// The largest file opened as a calculation, by Import or by the system: the
/// largest the library keeps. A test holds the two together.
pub(crate) const FILE_LIMIT: u64 = 8 * 1024 * 1024;

impl Calculator {
    /// Copies the whole calculation, each line's result beside it, to the
    /// clipboard through `cx`.
    pub(crate) fn copy_with_results(&self, cx: &mut App) {
        let text = export::with_results(&self.text(cx), &self.results);
        cx.write_to_clipboard(ClipboardItem::new_string(text));
    }

    /// Copies the results alone, one per line, to the clipboard through
    /// `cx`.
    pub(crate) fn copy_results_only(&self, cx: &mut App) {
        let text = export::results_only(&self.results);
        cx.write_to_clipboard(ClipboardItem::new_string(text));
    }

    /// Asks where to save, then writes the calculation there: as typed for
    /// a `.numi` file, with its results for anything else. The footer says
    /// when the file couldn't be written.
    pub(crate) fn save_as(&self, cx: &mut Context<'_, Self>) {
        let text = self.text(cx);
        let results = self.results.clone();
        let directory = dirs::document_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("."));
        let name = export::file_name(crate::library::title(&text).as_deref());
        let picked = cx.prompt_for_new_path(&directory, Some(&name));
        cx.spawn(async move |this, cx| {
            let path = match picked.await {
                Ok(Ok(Some(path))) => path,
                Ok(Ok(None)) | Err(_) => return,
                Ok(Err(error)) => {
                    tracing::error!(%error, "couldn't ask where to save");
                    return;
                }
            };
            let content = export::for_path(&path, &text, &results);
            let written = cx
                .background_executor()
                .spawn(async move { replace_file(&path, &content).map(|()| path) })
                .await;
            match written {
                Ok(path) => tracing::info!(path = %path.display(), "saved the calculation"),
                Err(error) => {
                    tracing::error!(%error, "couldn't save the calculation");
                    let _ = this.update(cx, |this, cx| {
                        this.show_notice(format!("Couldn't save the file: {error}"), cx);
                    });
                }
            }
        })
        .detach();
    }

    /// Asks for a text file and opens it as a new calculation. Numi reads
    /// `.txt` and `.numi`; any UTF-8 text file is taken.
    pub(crate) fn import_file(&mut self, cx: &mut Context<'_, Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Import".into()),
        });
        cx.spawn(async move |this, cx| {
            let path = match picked.await {
                Ok(Ok(Some(paths))) => match paths.into_iter().next() {
                    Some(path) => path,
                    None => return,
                },
                Ok(Ok(None)) | Err(_) => return,
                Ok(Err(error)) => {
                    tracing::error!(%error, "couldn't ask which file to import");
                    return;
                }
            };
            let read = cx
                .background_executor()
                .spawn(async move { read_text_file(&path, FILE_LIMIT) })
                .await;
            cx.update(|cx| match read {
                Ok(text) => with_calculator(cx, move |calculator, window, cx| {
                    calculator.open_new_with(&text, window, cx);
                }),
                Err(error) => {
                    tracing::error!(%error, "couldn't import the file");
                    let _ = this.update(cx, |this, cx| this.show_notice(error, cx));
                }
            });
        })
        .detach();
    }

    /// Opens the extensions folder in the file manager, making it first.
    pub(crate) fn open_extensions_folder(&mut self, cx: &mut Context<'_, Self>) {
        let Some(dir) = self.extensions_dir.clone() else {
            self.show_notice("This system has no folder for extensions", cx);
            return;
        };
        if let Err(error) = std::fs::create_dir_all(&dir) {
            tracing::error!(%error, dir = %dir.display(), "couldn't make the extensions folder");
            self.show_notice("Couldn't make the extensions folder", cx);
            return;
        }
        cx.open_with_system(&dir);
    }
}

/// The text of the file at `path`, to open as a calculation, its Windows
/// line ends made Unix ones. Only a regular file of at most `limit` bytes is
/// taken, and no more than one byte past that is read, however the file
/// grows meanwhile.
///
/// # Errors
///
/// Says why, naming the file, when it can't be read, isn't a regular file,
/// is larger than `limit`, or isn't UTF-8 text without NUL bytes.
pub(crate) fn read_text_file(path: &Path, limit: u64) -> Result<String, String> {
    let name = path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    );
    let failed = |error: io::Error| format!("Couldn't read {name}: {error}");
    if !fs::metadata(path).map_err(failed)?.is_file() {
        return Err(format!("{name} isn't a file"));
    }
    let file = File::open(path).map_err(failed)?;
    if !file.metadata().map_err(failed)?.is_file() {
        return Err(format!("{name} isn't a file"));
    }
    let mut bytes = Vec::new();
    file.take(limit.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(failed)?;
    if bytes.len() as u64 > limit {
        return Err(format!("{name} is too large"));
    }
    match String::from_utf8(bytes) {
        Ok(text) if !text.contains('\0') => Ok(text.replace("\r\n", "\n")),
        _ => Err(format!("{name} isn't a text file")),
    }
}

/// Writes `content` to `path` by way of a new file beside it, renamed into
/// place once complete, so a write that fails leaves what was there. A link
/// is followed and the file keeps its permissions.
///
/// # Errors
///
/// The error of writing or renaming the new file, or that `path` is
/// read-only.
fn replace_file(path: &Path, content: &str) -> io::Result<()> {
    static SAVES: AtomicU32 = AtomicU32::new(0);
    let target = fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let permissions = fs::metadata(&target)
        .ok()
        .map(|metadata| metadata.permissions());
    if permissions.as_ref().is_some_and(Permissions::readonly) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let temporary = target.with_file_name(format!(
        ".numero-export-{}-{}.tmp",
        std::process::id(),
        SAVES.fetch_add(1, Ordering::Relaxed)
    ));
    let mut file = File::create_new(&temporary)?;
    let written = file
        .write_all(content.as_bytes())
        .and_then(|()| permissions.map_or(Ok(()), |kept| file.set_permissions(kept)))
        .and_then(|()| file.sync_all())
        .and_then(|()| fs::rename(&temporary, &target));
    if written.is_err()
        && let Err(error) = fs::remove_file(&temporary)
    {
        tracing::warn!(%error, path = %temporary.display(), "couldn't remove a partial export");
    }
    written
}
