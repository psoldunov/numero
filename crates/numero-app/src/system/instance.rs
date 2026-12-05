//! One Numero at a time. The running app listens on a Unix socket; a second
//! launch hands it what it was asked to open, or nothing, which shows the
//! window, and exits. The same on Linux and macOS: on Linux the socket is
//! in `$XDG_RUNTIME_DIR`, which only the user can enter; on macOS, where
//! GPUI already brings a bundle forward but not a bare binary, it is in the
//! app's own data directory, also the user's alone.
//!
//! A message is one line of JSON: `{"open":[…]}`, each entry an
//! [`Opening`], or a file's path as bytes where it isn't UTF-8, one message
//! per connection; more than a message may hold go in several. A socket left behind by an app that crashed refuses the
//! connection; the next launch removes it and listens in its place.
//!
//! The running app also holds an exclusive lock on a file beside the socket.
//! Only the launch that takes the lock may remove or bind the socket, so
//! launches that start together can't both become the app.

use std::ffi::OsString;
use std::fs::{self, File, TryLockError};
use std::io::{self, BufRead as _, BufReader, Read as _, Write as _};
use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::net::{SocketAddr, UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use async_channel::Sender;
use serde::{Deserialize, Serialize};

use super::Event;
use super::opening::Opening;
use crate::app::APP_ID;

/// The longest message read, in bytes: room for the largest single opening,
/// a link's 1 MiB of text with every byte escaped to six.
const MAX_MESSAGE: u64 = 8 << 20;

/// The most openings one message may carry.
const MAX_OPENINGS: usize = 64;

/// Set to anything, a launch neither looks for a running Numero nor
/// listens for later ones: a developer knob, for running a build beside
/// the Numero in use, or several builds at once.
const OFF_SWITCH: &str = "NUMERO_NO_SINGLE_INSTANCE";

/// How long either side waits on the other.
const TIMEOUT: Duration = Duration::from_secs(2);

/// How long a launch waits before it looks again for a Numero that holds the
/// lock and doesn't listen yet, or any more.
const RETRY: Duration = Duration::from_millis(20);

#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Message {
    open: Vec<Entry>,
}

/// One opening as a message carries it.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
enum Entry {
    /// A file whose path isn't UTF-8, which JSON has no string for.
    RawFile {
        raw_file: Vec<u8>,
    },
    Plain(Opening),
}

impl From<&Opening> for Entry {
    /// The entry that carries `opening`.
    fn from(opening: &Opening) -> Self {
        match opening {
            Opening::File(path) if path.to_str().is_none() => Self::RawFile {
                raw_file: path.as_os_str().as_bytes().to_vec(),
            },
            other => Self::Plain(other.clone()),
        }
    }
}

impl From<Entry> for Opening {
    /// The opening `entry` carries.
    fn from(entry: Entry) -> Self {
        match entry {
            Entry::RawFile { raw_file } => Self::File(OsString::from_vec(raw_file).into()),
            Entry::Plain(opening) => opening,
        }
    }
}

/// Encodes `openings` as a message line.
fn encode(openings: &[Opening]) -> io::Result<Vec<u8>> {
    let mut line = serde_json::to_vec(&Message {
        open: openings.iter().map(Entry::from).collect(),
    })
    .map_err(io::Error::other)?;
    line.push(b'\n');
    Ok(line)
}

/// `openings` as message lines the running app accepts, in order: each of no
/// more than [`MAX_OPENINGS`] and [`MAX_MESSAGE`] bytes. An opening that
/// can't be encoded is left out and logged.
fn batches(openings: &[Opening]) -> Vec<Vec<u8>> {
    let fits = |line: &[u8]| openings.len() <= MAX_OPENINGS && line.len() as u64 <= MAX_MESSAGE;
    match encode(openings) {
        Ok(line) if openings.len() <= 1 || fits(&line) => vec![line],
        Err(error) if openings.len() <= 1 => {
            tracing::warn!(%error, ?openings, "can't hand this to the running Numero");
            Vec::new()
        }
        _ => {
            let (front, back) = openings.split_at(openings.len() / 2);
            [batches(front), batches(back)].concat()
        }
    }
}

/// Reads a message line, checking every opening in it.
fn decode(line: &[u8]) -> Result<Vec<Opening>, String> {
    let message: Message =
        serde_json::from_slice(line).map_err(|error| format!("not a message: {error}"))?;
    if message.open.len() > MAX_OPENINGS {
        return Err(format!("more than {MAX_OPENINGS} things to open at once"));
    }
    let openings: Vec<Opening> = message.open.into_iter().map(Opening::from).collect();
    if let Some(bad) = openings.iter().find(|opening| !opening.is_valid()) {
        return Err(format!("can't open {bad:?}"));
    }
    Ok(openings)
}

/// The socket's path.
fn socket_path() -> Option<PathBuf> {
    let dir = dirs::runtime_dir().or_else(|| dirs::data_dir().map(|dir| dir.join(APP_ID)))?;
    Some(dir.join(format!("{APP_ID}.sock")))
}

/// What a launch found.
#[derive(Debug)]
pub(crate) enum Claim {
    /// Another Numero runs and was handed the openings, as far as it took
    /// them; this one should exit.
    Forwarded,
    /// This is the one Numero, listening when it could.
    First(Option<Instance>),
}

/// Hands `openings` to the Numero already running, or becomes the one
/// that runs.
pub(crate) fn claim(openings: &[Opening]) -> Claim {
    if std::env::var_os(OFF_SWITCH).is_some() {
        tracing::info!("{OFF_SWITCH} is set; not looking for a running Numero");
        return Claim::First(None);
    }
    let Some(path) = socket_path() else {
        tracing::warn!("no runtime directory; a second launch will start a second Numero");
        return Claim::First(None);
    };
    claim_at(&path, openings, TIMEOUT)
}

/// [`claim`] on the socket at `path`, either side waiting up to `patience`
/// on the other.
///
/// Whatever listens on the socket is the running Numero, even one that
/// answers late or refuses a message: this launch hands over what it can and
/// ends. With nothing listening, the launch that takes the lock becomes the
/// app. One that finds the lock held waits for its holder to listen, or to
/// let go, and gives up after `patience` without becoming a second app.
/// Where the socket or the lock can't be used at all, the launch runs on its
/// own.
///
/// The messages are made before connecting: encoding a large batch takes
/// time the running app would count against its patience.
fn claim_at(path: &Path, openings: &[Opening], patience: Duration) -> Claim {
    if let Err(error) = SocketAddr::from_pathname(path) {
        tracing::error!(%error, path = %path.display(), "the socket's path is too long for the system; a second launch will start a second Numero");
        return Claim::First(None);
    }
    let messages = batches(openings);
    let deadline = Instant::now() + patience;
    loop {
        match UnixStream::connect(path) {
            Ok(stream) => {
                if let Err(error) = forward(stream, path, &messages, patience) {
                    tracing::warn!(%error, path = %path.display(), "the running Numero didn't take everything");
                }
                return Claim::Forwarded;
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                ) => {}
            Err(error) => {
                tracing::warn!(%error, path = %path.display(), "can't reach the socket; a second launch will start a second Numero");
                return Claim::First(None);
            }
        }
        match lock(path) {
            Ok(Some(lock)) => return take_over(path, lock, patience),
            Ok(None) if Instant::now() < deadline => thread::sleep(RETRY),
            Ok(None) => {
                tracing::warn!(path = %path.display(), "another Numero holds the lock and doesn't listen; leaving it be");
                return Claim::Forwarded;
            }
            Err(error) => {
                tracing::warn!(%error, path = %path.display(), "can't take the lock; a second launch will start a second Numero");
                return Claim::First(None);
            }
        }
    }
}

/// Takes the lock beside the socket at `path`, making the folder, the
/// user's alone, if it isn't there. Returns the locked file, which holds the
/// lock until it is closed, or `None` when another holds it.
///
/// # Errors
///
/// When the folder or the file can't be made, or can't be locked at all.
fn lock(path: &Path) -> io::Result<Option<File>> {
    if let Some(parent) = path.parent()
        && !parent.exists()
    {
        fs::create_dir_all(parent)?;
        fs::set_permissions(parent, fs::Permissions::from_mode(0o700))?;
    }
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path.with_extension("lock"))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

/// Listens at `path` as the one Numero, holding `lock`, after removing a
/// socket a closed Numero left there. The instance waits up to `patience`
/// on each later launch. Only the holder of the lock may call it.
fn take_over(path: &Path, lock: File, patience: Duration) -> Claim {
    match fs::remove_file(path) {
        Ok(()) => tracing::info!(path = %path.display(), "removed the socket a closed Numero left"),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => tracing::warn!(%error, "couldn't remove the old socket"),
    }
    match UnixListener::bind(path) {
        Ok(listener) => Claim::First(Some(Instance {
            listener,
            path: path.to_owned(),
            lock,
            patience,
        })),
        Err(error) => {
            tracing::warn!(%error, path = %path.display(), "couldn't listen for a second launch");
            Claim::First(None)
        }
    }
}

/// Sends `messages` to the Numero listening at `path`, the first over
/// `connected` and each further one over a connection of its own, waiting
/// up to `patience` for each to be written and answered.
///
/// # Errors
///
/// When it can't be reached, doesn't answer in time, or refuses a message;
/// the messages after that one aren't sent.
fn forward(
    connected: UnixStream,
    path: &Path,
    messages: &[Vec<u8>],
    patience: Duration,
) -> io::Result<()> {
    let mut connected = Some(connected);
    for line in messages {
        let stream = match connected.take() {
            Some(stream) => stream,
            None => UnixStream::connect(path)?,
        };
        send(stream, line, patience)?;
    }
    Ok(())
}

/// Writes the message `line` to `stream` and waits up to `patience` for each
/// write and read.
///
/// The write side stays open: the newline ends the message, and the running
/// app may have answered and closed already, which macOS reports as
/// `NotConnected` on shutting down.
///
/// # Errors
///
/// When writing or reading fails or takes longer than `patience`, or the
/// answer isn't `ok`.
fn send(mut stream: UnixStream, line: &[u8], patience: Duration) -> io::Result<()> {
    stream.set_write_timeout(Some(patience))?;
    stream.set_read_timeout(Some(patience))?;
    stream.write_all(line)?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer)?;
    if answer.trim() == "ok" {
        Ok(())
    } else {
        Err(io::Error::other(format!("it answered {answer:?}")))
    }
}

/// The listening socket of the one Numero.
#[derive(Debug)]
pub(crate) struct Instance {
    listener: UnixListener,
    path: PathBuf,
    /// Keeps other launches from taking the socket over.
    lock: File,
    /// How long it waits on a second launch.
    patience: Duration,
}

impl Instance {
    /// Answers second launches on a thread of its own, sending what each
    /// asks for to `events` as [`Event::Open`]. Returns the socket's path,
    /// to remove on quitting.
    pub(crate) fn serve(self, events: Sender<Event>) -> PathBuf {
        let Self {
            listener,
            path,
            lock,
            patience,
        } = self;
        let spawned = thread::Builder::new()
            .name("numero-instance".to_owned())
            .spawn(move || {
                let _held = lock;
                for stream in listener.incoming() {
                    match stream {
                        Ok(stream) => {
                            if let Some(openings) = answer(stream, patience)
                                && events.send_blocking(Event::Open(openings)).is_err()
                            {
                                return;
                            }
                        }
                        Err(error) => tracing::warn!(%error, "a second launch couldn't connect"),
                    }
                }
            });
        if let Err(error) = spawned {
            tracing::warn!(%error, "couldn't listen for a second launch");
        }
        path
    }
}

/// Reads one message from a second launch on `stream` and answers it,
/// waiting up to `patience` for each read and write. Returns what it asked
/// to open, or `None` when the message was refused.
fn answer(mut stream: UnixStream, patience: Duration) -> Option<Vec<Opening>> {
    let read = (|| {
        stream.set_read_timeout(Some(patience))?;
        stream.set_write_timeout(Some(patience))?;
        let mut line = Vec::new();
        BufReader::new((&stream).take(MAX_MESSAGE)).read_until(b'\n', &mut line)?;
        Ok::<_, io::Error>(line)
    })();
    let decoded = read
        .map_err(|error| error.to_string())
        .and_then(|line| decode(&line));
    let reply: &[u8] = if decoded.is_ok() {
        b"ok\n"
    } else {
        b"refused\n"
    };
    if let Err(error) = stream.write_all(reply) {
        tracing::debug!(%error, "couldn't answer a second launch");
    }
    decoded
        .inspect(|openings| {
            tracing::info!(
                count = openings.len(),
                "a second launch asked to show Numero"
            )
        })
        .inspect_err(|error| tracing::warn!(%error, "refused a second launch's message"))
        .ok()
}

/// Removes the socket at `path` on quitting, so the next launch needn't.
pub(crate) fn release(path: &Path) {
    if let Err(error) = fs::remove_file(path)
        && error.kind() != io::ErrorKind::NotFound
    {
        tracing::debug!(%error, "couldn't remove the socket");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system::opening::Link;

    /// How long a test's launches wait on each other: far longer than a
    /// loaded machine needs, so only a hang can use it up.
    const PATIENCE: Duration = Duration::from_secs(60);

    /// One opening of each shape: a file, a new-calculation link and a show
    /// link.
    fn openings() -> Vec<Opening> {
        vec![
            Opening::File(PathBuf::from("/tmp/a.numi")),
            Opening::Link(Link::New {
                text: "1 + 1".to_owned(),
            }),
            Opening::Link(Link::Show),
        ]
    }

    /// A folder for a test's socket, directly under `/tmp`: a socket's path
    /// has about a hundred bytes, and `TMPDIR` can use them all up.
    ///
    /// # Panics
    ///
    /// When the folder can't be made.
    fn socket_dir() -> tempfile::TempDir {
        tempfile::Builder::new()
            .prefix("numero")
            .tempdir_in("/tmp")
            .unwrap()
    }

    #[test]
    fn a_socket_path_too_long_for_the_system_still_launches() {
        let dir = socket_dir();
        let path = dir.path().join("x".repeat(200)).join("numero.sock");

        assert!(matches!(claim_at(&path, &[], PATIENCE), Claim::First(None)));
        assert!(!path.parent().unwrap().exists());
    }

    #[test]
    fn a_message_round_trips() {
        let line = encode(&openings()).unwrap();
        assert_eq!(line.last(), Some(&b'\n'));
        assert_eq!(decode(&line).unwrap(), openings());
        assert_eq!(decode(&encode(&[]).unwrap()).unwrap(), []);
    }

    #[test]
    fn a_path_that_isnt_utf8_reaches_the_running_numero() {
        let path = PathBuf::from(OsString::from_vec(b"/tmp/caf\xe9.numi".to_vec()));
        let sent = vec![Opening::File(path), Opening::Link(Link::Show)];

        let lines = batches(&sent);

        assert_eq!(lines.len(), 1);
        assert_eq!(decode(&lines[0]), Ok(sent));
    }

    #[test]
    fn a_bad_message_is_refused() {
        assert!(decode(b"hello\n").is_err());
        assert!(decode(br#"{"open":[{"file":"relative.numi"}]}"#).is_err());
        assert!(decode(br#"{"open":[{"link":{"open":{"name":""}}}]}"#).is_err());
        let many = vec![Opening::Link(Link::Show); MAX_OPENINGS + 1];
        assert!(decode(&encode(&many).unwrap()).is_err());
    }

    #[test]
    fn a_second_launch_hands_its_openings_to_the_first() {
        let dir = socket_dir();
        let path = dir.path().join("run").join("numero.sock");
        let Claim::First(Some(first)) = claim_at(&path, &[], PATIENCE) else {
            panic!("the first launch should listen");
        };
        let (events, received) = async_channel::unbounded();
        first.serve(events);

        assert!(matches!(
            claim_at(&path, &openings(), PATIENCE),
            Claim::Forwarded
        ));

        let Ok(Event::Open(got)) = received.recv_blocking() else {
            panic!("the first launch should hear of the second");
        };
        assert_eq!(got, openings());
        assert_eq!(
            fs::metadata(path.parent().unwrap())
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
    }

    #[test]
    fn launches_that_compete_for_the_socket_leave_one_numero() {
        let dir = socket_dir();
        for round in 0..20 {
            let path = dir.path().join(format!("numero-{round}.sock"));
            drop(UnixListener::bind(&path).unwrap());
            let start = std::sync::Barrier::new(8);
            let (events, _received) = async_channel::unbounded();
            let firsts = thread::scope(|scope| {
                let launches: Vec<_> = (0..8)
                    .map(|_| {
                        scope.spawn(|| {
                            start.wait();
                            match claim_at(&path, &[], PATIENCE) {
                                Claim::First(instance) => {
                                    instance.map(|instance| instance.serve(events.clone()));
                                    1
                                }
                                Claim::Forwarded => 0,
                            }
                        })
                    })
                    .collect();
                launches
                    .into_iter()
                    .map(|launch| launch.join().unwrap())
                    .sum::<usize>()
            });
            assert_eq!(firsts, 1, "round {round}");
        }
    }

    #[test]
    fn a_numero_that_answers_late_is_still_the_one_running() {
        let dir = socket_dir();
        let path = dir.path().join("numero.sock");
        let _busy = UnixListener::bind(&path).unwrap();

        let soon = Duration::from_millis(50);
        assert!(matches!(claim_at(&path, &[], soon), Claim::Forwarded));
    }

    #[test]
    fn more_openings_than_a_message_holds_all_arrive() {
        let dir = socket_dir();
        let path = dir.path().join("numero.sock");
        let Claim::First(Some(first)) = claim_at(&path, &[], PATIENCE) else {
            panic!("the first launch should listen");
        };
        let (events, received) = async_channel::unbounded();
        first.serve(events);
        let files = (0..MAX_OPENINGS * 2 + 3)
            .map(|index| Opening::File(PathBuf::from(format!("/tmp/{index}.txt"))));
        let long = std::iter::repeat_n(
            Opening::Link(Link::New {
                text: "\u{1}".repeat(1 << 20),
            }),
            2,
        );
        let asked: Vec<Opening> = files.chain(long).collect();

        let connected = UnixStream::connect(&path).unwrap();
        forward(connected, &path, &batches(&asked), PATIENCE).unwrap();

        let mut got = Vec::new();
        while got.len() < asked.len() {
            let Ok(Event::Open(batch)) = received.recv_blocking() else {
                panic!("the first launch should hear of every opening");
            };
            got.extend(batch);
        }
        assert_eq!(got, asked);
    }

    #[test]
    fn a_socket_left_behind_is_taken_over() {
        let dir = socket_dir();
        let path = dir.path().join("numero.sock");
        drop(UnixListener::bind(&path).unwrap());
        assert!(path.exists());

        assert!(matches!(
            claim_at(&path, &[], PATIENCE),
            Claim::First(Some(_))
        ));
    }
}
