//! The extensions folder on disk: the seed `Default.js` and the sorted,
//! recursive list of `*.js` files to run.

use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

/// The file seeded into an empty extensions folder.
pub const DEFAULT_FILE: &str = "Default.js";

/// Maximum on-disk source size of one extension.
const MAX_SCRIPT_BYTES: usize = 1024 * 1024;

/// What `Default.js` starts as: Numi's three examples, all commented out.
pub const DEFAULT_SOURCE: &str = r#"// Numero extensions
// Every .js file in this folder (and its subfolders) runs once when Numero
// starts, so restart Numero after changing one. Remove the leading "//" to
// try an example.

// A variable every document can use:
// numi.setVariable("budget", { "double": 250, "unitId": "USD" });
// numi.setVariable("answer", 42);

// A new unit: 1 horse is 2.4 metres, so "3 horses in m" gives 7.2 m.
// numi.addUnit({
//     "id": "horse",
//     "phrases": "horse, horses, hrs",
//     "baseUnitId": "m",
//     "format": "hrs",
//     "ratio": 2.4,
// });

// A new function: zum(2; 3) adds its two arguments and gives 5.
// numi.addFunction({ "id": "zum", "phrases": "zum" }, function (values) {
//     return { "double": values[0].double + values[1].double };
// });

// log("anything") writes a line to the extensions log.
"#;

/// Creates `dir` if needed and seeds `Default.js` when no entry exists at that path.
///
/// # Errors
///
/// Returns filesystem errors from creating the folder or creating and writing the script.
pub fn seed(dir: &Path) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let default = dir.join(DEFAULT_FILE);
    match std::fs::File::create_new(default) {
        Ok(mut file) => file.write_all(DEFAULT_SOURCE.as_bytes()),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(error),
    }
}

/// A script to run: its path relative to the folder (with `/`) and where
/// it lives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptFile {
    pub name: String,
    pub path: PathBuf,
}

/// Reads the UTF-8 script at `path`, keeping at most one byte past the source limit.
///
/// # Errors
/// Returns I/O errors, or invalid-data errors for oversized or non-UTF-8 sources.
pub fn read_source(path: &Path) -> io::Result<String> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(MAX_SCRIPT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_SCRIPT_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("script exceeds the {MAX_SCRIPT_BYTES}-byte limit"),
        ));
    }
    String::from_utf8(bytes).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

/// Every `*.js` file under `dir`, in nested folders too, sorted by
/// relative path. Unreadable folders become errors in the second list.
pub fn scripts(dir: &Path) -> (Vec<ScriptFile>, Vec<String>) {
    let mut found = Vec::new();
    let mut errors = Vec::new();
    walk(dir, dir, &mut found, &mut errors);
    found.sort_by(|a, b| a.name.cmp(&b.name));
    (found, errors)
}

/// Adds scripts under `dir` to `found`, naming them relative to `root`, and
/// appends directory-read failures to `errors`. Follows file links but skips directory links.
fn walk(root: &Path, dir: &Path, found: &mut Vec<ScriptFile>, errors: &mut Vec<String>) {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) => {
            errors.push(format!("Error reading {}: {error}", dir.display()));
            return;
        }
    };
    walk_entries(root, dir, entries, found, errors);
}

/// Discovers scripts from directory `entries`, relative to `root`, collecting paths and errors.
fn walk_entries(
    root: &Path,
    dir: &Path,
    entries: impl IntoIterator<Item = io::Result<std::fs::DirEntry>>,
    found: &mut Vec<ScriptFile>,
    errors: &mut Vec<String>,
) {
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                errors.push(format!("Error reading {}: {error}", dir.display()));
                continue;
            }
        };
        let path = entry.path();
        let kind = match entry.file_type() {
            Ok(kind) => kind,
            Err(error) => {
                errors.push(format!("Error reading {}: {error}", path.display()));
                continue;
            }
        };
        if kind.is_dir() {
            walk(root, &path, found, errors);
        } else if is_script(&path) && (kind.is_file() || path.is_file()) {
            found.push(ScriptFile {
                name: relative_name(root, &path),
                path,
            });
        }
    }
}

/// Returns whether `path` has the JavaScript file extension.
fn is_script(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext == "js")
}

/// Returns the slash-separated display name of `path` relative to `root`, when possible.
fn relative_name(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directory_entry_errors_do_not_hide_readable_scripts() {
        let dir = tempfile::tempdir().expect("directory");
        std::fs::write(dir.path().join("readable.js"), "").expect("script");
        let entries = [
            Err(io::Error::other("entry unavailable")),
            std::fs::read_dir(dir.path())
                .expect("entries")
                .next()
                .expect("entry"),
        ];
        let mut found = Vec::new();
        let mut errors = Vec::new();
        walk_entries(dir.path(), dir.path(), entries, &mut found, &mut errors);
        assert_eq!(found.len(), 1);
        assert_eq!(errors.len(), 1);
        assert!(errors[0].contains(&dir.path().display().to_string()));
        assert!(errors[0].contains("entry unavailable"));
    }
}
