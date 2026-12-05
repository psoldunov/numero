//! `numero [--fetch] [--no-extensions] [FILE]`: evaluate a document (a
//! file, or stdin) and print each line beside its result, then the grand
//! total. Uses the cached exchange rates; `--fetch` refreshes them from the
//! network first. JavaScript extensions load from the extensions folder
//! unless `--no-extensions` is given; their errors go to stderr.

use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use numero_engine::{
    Config, Engine, EvalContext, LineKind, date_time_locale, locale_for_language, number_separators,
};
use unicode_width::UnicodeWidthStr;

const USAGE: &str = "usage: numero [--fetch] [--no-extensions] [FILE]\n\nEvaluates FILE (or stdin) line by line.\n  --fetch           refresh currency rates before evaluating\n  --no-extensions   skip the JavaScript extensions folder";

/// The document size limit in bytes, matching the desktop calculation library.
const MAX_DOCUMENT_BYTES: u64 = 8 * 1024 * 1024;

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
/// Returns an error for oversized documents, read failures or invalid UTF-8.
fn read_document(path: Option<&Path>) -> io::Result<String> {
    let mut bytes = Vec::new();
    let limit = MAX_DOCUMENT_BYTES + 1;
    match path {
        Some(path) if path != Path::new("-") => {
            std::fs::File::open(path)?
                .take(limit)
                .read_to_end(&mut bytes)?;
        }
        _ => {
            io::stdin().lock().take(limit).read_to_end(&mut bytes)?;
        }
    }
    if bytes.len() as u64 > MAX_DOCUMENT_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("document exceeds the limit of {MAX_DOCUMENT_BYTES} bytes"),
        ));
    }
    String::from_utf8(bytes).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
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

/// Configure separators and regional date and time formatting for the CLI.
fn locale_config() -> Config {
    let (decimal_separator, grouping_separator) = effective_locale("LC_NUMERIC")
        .as_deref()
        .and_then(std::ffi::OsStr::to_str)
        .map_or(('.', ','), number_separators);
    let date_time = effective_locale("LC_TIME")
        .as_deref()
        .and_then(std::ffi::OsStr::to_str)
        .and_then(date_time_locale);
    Config {
        decimal_separator,
        grouping_separator: Some(grouping_separator),
        date_time,
        ..Config::default()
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
    let mut engine = Engine::new(locale_config());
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

/// Expand tabs in the supplied line at eight-column terminal stops.
fn expand_tabs(line: &str) -> std::borrow::Cow<'_, str> {
    if !line.contains('\t') {
        return line.into();
    }
    const TAB_WIDTH: usize = 8;
    let mut expanded = String::new();
    let mut column = 0;
    for (index, segment) in line.split('\t').enumerate() {
        if index != 0 {
            let spaces = TAB_WIDTH - column % TAB_WIDTH;
            expanded.extend(std::iter::repeat_n(' ', spaces));
            column += spaces;
        }
        expanded.push_str(segment);
        column += segment.width();
    }
    expanded.into()
}

/// Writes each document line beside its result and appends the grand total.
/// Lines wider than the alignment limit get the minimum gap before their result.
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
        .map(|line| expand_tabs(line.strip_suffix('\r').unwrap_or(line)))
        .collect::<Vec<_>>();
    const TOTAL_LABEL: &str = "Total";
    const MAX_ALIGNED: usize = 120;
    let width = lines
        .iter()
        .map(|line| line.width())
        .filter(|&width| width <= MAX_ALIGNED)
        .chain(evaluation.grand_total.as_ref().map(|_| TOTAL_LABEL.len()))
        .max()
        .unwrap_or(0);
    for (line, result) in lines.into_iter().zip(evaluation.lines) {
        let shown = match result.kind {
            LineKind::Error => "⚠".to_string(),
            _ => result.display.unwrap_or_default(),
        };
        let padding = width.saturating_sub(line.width()) + 2;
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
    #[test]
    fn long_lines_do_not_widen_the_result_column() {
        let long = format!("# {}", "文字".repeat(2_000));
        let document = format!("{long}\n1");
        let evaluation = Engine::default().evaluate_document(&document, &EvalContext::system());
        let mut output = Vec::new();
        write_evaluation(&mut output, &document, evaluation).expect("write evaluation");
        let output = String::from_utf8(output).expect("UTF-8");
        let mut lines = output.lines();
        let (header, result) = lines
            .next()
            .expect("header")
            .split_once('│')
            .expect("column");
        assert!(header == format!("{long}  "));
        assert_eq!(result, " ");
        assert_eq!(lines.next(), Some("1      │ 1"));
        assert_eq!(lines.next(), Some("Total  │ 1"));
        assert_eq!(lines.next(), None);
    }
}
