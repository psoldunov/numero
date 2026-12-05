//! `numero [--fetch] [--no-extensions] [FILE]`: evaluate a document (a
//! file, or stdin) and print each line beside its result, then the grand
//! total. Uses the cached exchange rates; `--fetch` refreshes them from the
//! network first. JavaScript extensions load from the extensions folder
//! unless `--no-extensions` is given; their errors go to stderr.

use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use numero_engine::{Config, Engine, EvalContext, LineKind, locale_for_language};
use unicode_width::UnicodeWidthStr;

const USAGE: &str = "usage: numero [--fetch] [--no-extensions] [FILE]\n\nEvaluates FILE (or stdin) line by line.\n  --fetch           refresh currency rates before evaluating\n  --no-extensions   skip the JavaScript extensions folder";

struct Args {
    fetch: bool,
    extensions: bool,
    path: Option<PathBuf>,
}

/// Parses OS-native arguments after the program name. Returns `None` for help
/// or the options and input path to evaluate.
///
/// # Errors
///
/// Returns usage text for invalid flags or an extra path.
fn parse_args(args_os: impl IntoIterator<Item = OsString>) -> Result<Option<Args>, String> {
    let mut args = Args {
        fetch: false,
        extensions: true,
        path: None,
    };
    for arg in args_os {
        match arg.to_str() {
            Some("--fetch") => args.fetch = true,
            Some("--no-extensions") => args.extensions = false,
            Some("-h" | "--help") => return Ok(None),
            _ if arg.as_encoded_bytes().starts_with(b"-") && arg != "-" => {
                return Err(format!(
                    "unknown option {}\n\n{USAGE}",
                    arg.to_string_lossy()
                ));
            }
            _ if args.path.is_none() => args.path = Some(arg.into()),
            _ => return Err(USAGE.into()),
        }
    }
    Ok(Some(args))
}

/// Returns UTF-8 text from the given path, or stdin for `None` or `-`.
///
/// # Errors
///
/// Returns any read or UTF-8 decoding error.
fn read_document(path: Option<&Path>) -> io::Result<String> {
    match path {
        Some(path) if path != Path::new("-") => std::fs::read_to_string(path),
        _ => {
            let mut document = String::new();
            std::io::stdin().read_to_string(&mut document)?;
            Ok(document)
        }
    }
}

/// Returns fresh rates when requested and available, or falls back to the cache.
fn load_rates(fetch: bool) -> Option<numero_engine::Rates> {
    if fetch {
        match numero_rates::fetch() {
            Ok(rates) => {
                if let Err(error) = numero_rates::save_cache(&rates) {
                    eprintln!("numero: could not cache rates: {error}");
                }
                return Some(rates);
            }
            Err(error) => eprintln!("numero: could not fetch rates: {error}"),
        }
    }
    numero_rates::load_cached()
}

/// Loads scripts into the supplied engine and prints extension errors to stderr.
fn load_extensions(engine: &mut Engine) {
    let Some(dir) = numero_extensions::extensions_dir() else {
        return;
    };
    let log = numero_extensions::load(&dir, engine);
    for error in log.errors() {
        eprintln!("numero: extension: {error}");
    }
}

/// Returns the first nonempty locale tag from LC_ALL, the named category,
/// and LANG, in that order.
fn effective_locale(category: &str) -> Option<OsString> {
    ["LC_ALL", category, "LANG"]
        .into_iter()
        .filter_map(std::env::var_os)
        .find(|tag| !tag.is_empty())
}

/// Returns the platform decimal and grouping characters for an installed locale.
/// Returns no pair if the locale utility or a supported separator is unavailable.
fn system_separators(tag: &str) -> Option<(char, char)> {
    let output = Command::new("locale")
        .args(["decimal_point", "thousands_sep"])
        .env("LC_ALL", tag)
        .output()
        .ok()?;
    if !output.status.success() || !output.stderr.is_empty() {
        return None;
    }
    let mut lines = str::from_utf8(&output.stdout).ok()?.lines();
    let decimal = lines.next()?.parse::<char>().ok()?;
    let grouping = lines.next()?.parse::<char>().ok()?;
    (decimal != grouping
        && matches!(decimal, '.' | ',')
        && matches!(
            grouping,
            '.' | ',' | ' ' | '\u{a0}' | '\u{202f}' | '\'' | '’'
        ))
    .then_some((decimal, grouping))
}

/// Configures number parsing and display using the effective numeric locale.
/// Uses common separators when the operating system lacks the requested locale.
fn numeric_config() -> Config {
    let Some(tag) = effective_locale("LC_NUMERIC") else {
        return Config::default();
    };
    let Some(tag) = tag.to_str() else {
        return Config::default();
    };
    let (decimal_separator, grouping_separator) =
        system_separators(tag).unwrap_or_else(|| fallback_separators(tag));
    Config {
        decimal_separator,
        grouping_separator: Some(grouping_separator),
        ..Config::default()
    }
}

/// Returns the fallback number separators for a POSIX or BCP-47 locale tag.
fn fallback_separators(tag: &str) -> (char, char) {
    let Some(base) = tag.split(['.', '@']).next() else {
        return ('.', ',');
    };
    let base = base.to_ascii_lowercase().replace('_', "-");
    match (locale_for_language(tag), base.as_str()) {
        (
            _,
            "es-419" | "es-cu" | "es-do" | "es-gt" | "es-hn" | "es-mx" | "es-ni" | "es-pa"
            | "es-pe" | "es-pr" | "es-sv" | "es-us",
        ) => ('.', ','),
        (_, "es-cr" | "fr-ca") => (',', '\u{a0}'),
        (Some("af" | "cs" | "de-AT" | "fi" | "no" | "pl" | "pt-PT" | "ru" | "sv" | "uk"), _) => {
            (',', '\u{a0}')
        }
        (Some("fr"), _) => (',', '\u{202f}'),
        (Some("bs-BA" | "da" | "de" | "es" | "it" | "nl" | "nl-BE" | "pt-BR" | "ro" | "tr"), _) => {
            (',', '.')
        }
        (Some("de-CH"), _) => ('.', '’'),
        _ => ('.', ','),
    }
}

/// Evaluates the requested document and returns the CLI exit status.
fn main() -> ExitCode {
    let args = match parse_args(std::env::args_os().skip(1)) {
        Ok(Some(args)) => args,
        Ok(None) => return output_status(writeln!(io::stdout().lock(), "{USAGE}")),
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(2);
        }
    };
    let document = match read_document(args.path.as_deref()) {
        Ok(document) => document,
        Err(error) => {
            eprintln!("numero: {error}");
            return ExitCode::FAILURE;
        }
    };
    let mut engine = Engine::new(numeric_config());
    if let Some(tag) = effective_locale("LC_MESSAGES")
        && let Some(locale) = tag.to_str().and_then(locale_for_language)
        && let Err(error) = engine.set_locale(locale)
    {
        eprintln!("numero: {error}");
        return ExitCode::FAILURE;
    }
    if let Some(rates) = load_rates(args.fetch) {
        engine.set_rates(rates);
    }
    if args.extensions {
        load_extensions(&mut engine);
    }
    let document = document.strip_suffix('\n').unwrap_or(&document);
    let evaluation = engine.evaluate_document(document, &EvalContext::system());
    output_status(write_evaluation(
        &mut io::stdout().lock(),
        document,
        evaluation,
    ))
}

/// Writes each document line beside its result and appends the grand total.
///
/// # Errors
///
/// Returns errors from writing to or flushing the supplied output.
fn write_evaluation(
    output: &mut impl Write,
    document: &str,
    evaluation: numero_engine::Evaluation,
) -> io::Result<()> {
    let lines = document
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line));
    const TOTAL_LABEL: &str = "Total";
    let width = lines
        .clone()
        .map(UnicodeWidthStr::width)
        .chain(evaluation.grand_total.as_ref().map(|_| TOTAL_LABEL.len()))
        .max()
        .unwrap_or(0);
    for (line, result) in lines.zip(evaluation.lines) {
        let shown = match result.kind {
            LineKind::Error => "⚠".to_string(),
            _ => result.display.unwrap_or_default(),
        };
        let padding = width - line.width() + 2;
        writeln!(output, "{line}{:padding$}│ {shown}", "")?;
    }
    if let Some(total) = evaluation.grand_total {
        writeln!(output, "{TOTAL_LABEL:<width$}  │ {total}")?;
    }
    output.flush()
}

/// Reports output errors and returns success if the reader closed the pipe.
fn output_status(result: io::Result<()>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("numero: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::ffi::OsStringExt;

    use super::*;

    /// Preserves the original bytes of a Unix path that is not valid UTF-8.
    #[test]
    fn non_utf8_paths_keep_their_bytes() {
        let path = OsString::from_vec(b"calculation-\xff.txt".to_vec());
        let args = parse_args([path.clone()])
            .expect("valid path")
            .expect("evaluate");
        assert_eq!(args.path, Some(PathBuf::from(path)));
    }
}
