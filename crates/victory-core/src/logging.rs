//! One tracing setup for every binary.
//!
//! Filter with `VICTORY_LOG` (falls back to `RUST_LOG`), e.g.
//! `VICTORY_LOG=victory_loader=trace,info`. Debug and trace output exist
//! only in builds with the `diagnostics` feature; a plain release build
//! logs info and above whatever the filter asks for.

use std::fmt;
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use tracing_subscriber::filter::LevelFilter;
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, Layer};

/// The most verbose level this build can log.
const CAP: LevelFilter = if cfg!(feature = "diagnostics") {
    LevelFilter::TRACE
} else {
    LevelFilter::INFO
};

#[derive(Clone)]
struct FileWriter(Arc<Mutex<File>>);

impl FileWriter {
    fn create(path: &Path) -> io::Result<Self> {
        let file = OpenOptions::new().create_new(true).write(true).open(path)?;
        Ok(Self(Arc::new(Mutex::new(file))))
    }
}

impl Write for FileWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .write(bytes)
    }

    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .write_all(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).flush()
    }
}

static FILE: OnceLock<FileWriter> = OnceLock::new();

/// Attach a new session file before `init`. Existing files are never truncated.
pub fn enable_file(path: &Path) -> io::Result<()> {
    crate::policy::ensure_outside_repo(path).map_err(|e| io::Error::other(e.to_string()))?;
    if FILE.get().is_some() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "a session log is already open",
        ));
    }
    let file = FileWriter::create(path)?;
    FILE.set(file).map_err(|_| {
        io::Error::new(
            io::ErrorKind::AlreadyExists,
            "a session log is already open",
        )
    })
}

/// CLI milestones that must not change the runner's stdout progress protocol.
pub fn record(args: fmt::Arguments<'_>) {
    let Some(file) = FILE.get() else { return };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let mut file = file.0.lock().unwrap_or_else(|e| e.into_inner());
    let _ = writeln!(
        file,
        "[{}.{:03}] {args}",
        now.as_secs(),
        now.subsec_millis()
    );
}

/// A panic must not deadlock if it occurred while a log writer held the lock.
pub fn record_panic(args: fmt::Arguments<'_>) {
    if let Some(file) = FILE.get() {
        append_panic(file, args);
    }
}

fn append_panic(file: &FileWriter, args: fmt::Arguments<'_>) {
    if let Ok(mut file) = file.0.try_lock() {
        let _ = writeln!(file, "RUST PANIC: {args}");
    }
}

fn subscriber<W>(console: W, filter: EnvFilter, file: Option<FileWriter>) -> impl SubscriberInitExt
where
    W: for<'a> MakeWriter<'a> + Send + Sync + 'static,
{
    let console = tracing_subscriber::fmt::layer()
        .with_target(true)
        .with_writer(console)
        .with_filter(filter);
    // A quiet launcher console must not suppress the session's INFO diagnostics.
    let file = file.map(|writer| {
        tracing_subscriber::fmt::layer()
            .with_target(true)
            .with_ansi(false)
            .with_writer(move || writer.clone())
            .with_filter(LevelFilter::INFO)
    });
    tracing_subscriber::registry()
        .with(CAP)
        .with(console)
        .with(file)
}

pub fn init(default_level: &str) {
    let filter = std::env::var("VICTORY_LOG")
        .or_else(|_| std::env::var("RUST_LOG"))
        .ok()
        .and_then(|v| EnvFilter::try_new(v).ok())
        .unwrap_or_else(|| EnvFilter::new(default_level));
    let _ = subscriber(std::io::stderr, filter, FILE.get().cloned()).try_init();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Default)]
    struct Buffer(Arc<Mutex<Vec<u8>>>);

    impl Write for Buffer {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn info_diagnostics_reach_the_file_when_the_console_is_warn_only() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.log");
        let file = FileWriter::create(&path).unwrap();
        let console = Buffer::default();
        let sink = console.clone();
        let _guard =
            subscriber(move || sink.clone(), EnvFilter::new("warn"), Some(file)).set_default();
        tracing::info!("pipeline-recording-info");
        tracing::warn!("pipeline-warning");
        let text = std::fs::read_to_string(path).unwrap();
        assert!(text.contains("pipeline-recording-info") && text.contains("pipeline-warning"));
        assert!(!text.contains('\u{1b}'));
        let console = String::from_utf8(console.0.lock().unwrap().clone()).unwrap();
        assert!(!console.contains("pipeline-recording-info"));
        assert!(console.contains("pipeline-warning"));
    }

    #[test]
    fn session_files_do_not_overwrite_an_existing_log() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.log");
        std::fs::write(&path, b"keep this log").unwrap();
        assert!(FileWriter::create(&path).is_err());
        assert_eq!(std::fs::read(path).unwrap(), b"keep this log");
    }

    #[test]
    fn concurrent_writers_keep_complete_messages() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.log");
        let file = FileWriter::create(&path).unwrap();
        std::thread::scope(|s| {
            for n in 0..8 {
                let mut writer = file.clone();
                s.spawn(move || {
                    for _ in 0..100 {
                        writer
                            .write_all(format!("writer-{n}\n").as_bytes())
                            .unwrap();
                    }
                });
            }
        });
        let text = std::fs::read_to_string(path).unwrap();
        assert_eq!(text.lines().count(), 800);
        assert!(
            text.lines()
                .all(|line| line.starts_with("writer-") && line.len() == 8)
        );
    }

    #[test]
    fn panic_reporting_does_not_wait_on_an_existing_writer() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.log");
        let file = FileWriter::create(&path).unwrap();
        let guard = file.0.lock().unwrap();
        append_panic(&file, format_args!("already locked"));
        drop(guard);
        append_panic(&file, format_args!("panic details"));
        assert!(
            std::fs::read_to_string(path)
                .unwrap()
                .contains("panic details")
        );
    }
}
