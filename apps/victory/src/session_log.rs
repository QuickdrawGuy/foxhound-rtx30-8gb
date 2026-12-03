//! Automatic per-command diagnostics for direct/XSEmu launches.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use victory_core::logging;

const KEEP_LOGS: usize = 20;
const KINDS: [&str; 4] = ["run", "warm", "shaders", "translate"];

pub(crate) struct Session {
    kind: &'static str,
    path: PathBuf,
}

fn kind(args: &[OsString]) -> Option<&'static str> {
    if args
        .iter()
        .any(|arg| arg == "--these" || arg.to_string_lossy().starts_with("--these="))
    {
        return None;
    }
    KINDS
        .iter()
        .copied()
        .find(|name| args.first().is_some_and(|arg| arg == name))
}

fn directory() -> Result<PathBuf> {
    if let Ok(cfg) = victory_core::Config::load() {
        return cfg.data_subdir("logs");
    }
    // A malformed config should itself be diagnosable. XSEmu supplies this
    // directory independently of its config file.
    let data = std::env::var_os("VICTORY_DATA_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("victory/data")))
        .unwrap_or_else(|| std::env::temp_dir().join("foxhound/data"));
    let dir = data.join("logs");
    victory_core::ensure_outside_repo(&dir)?;
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    Ok(dir)
}

fn owned_log(path: &Path) -> bool {
    if path.extension().is_none_or(|e| e != "log") {
        return false;
    }
    let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
        return false;
    };
    let fields: Vec<_> = stem.split('-').collect();
    fields.len() == 4
        && fields[0] == "foxhound"
        && KINDS.contains(&fields[1])
        && fields[2].parse::<u128>().is_ok()
        && fields[3].parse::<u32>().is_ok()
}

fn prune(dir: &Path, current: &Path, keep: usize) -> std::io::Result<()> {
    let mut logs = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_file() && owned_log(&entry.path()) {
            logs.push((entry.metadata()?.modified()?, entry.path()));
        }
    }
    logs.sort();
    let remove = logs.len().saturating_sub(keep.max(1));
    for (_, path) in logs.into_iter().filter(|(_, p)| p != current).take(remove) {
        // An older log still open on Windows may not be removable. Keep it.
        let _ = std::fs::remove_file(path);
    }
    Ok(())
}

pub(crate) fn prepare() -> Option<Session> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let kind = kind(&args)?;
    let opened = (|| -> Result<Session> {
        let dir = directory()?;
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let path = dir.join(format!(
            "foxhound-{kind}-{stamp}-{}.log",
            std::process::id()
        ));
        logging::enable_file(&path)?;
        if let Err(error) = prune(&dir, &path, KEEP_LOGS) {
            logging::record(format_args!("log retention could not finish: {error}"));
        }
        Ok(Session { kind, path })
    })();
    let session = match opened {
        Ok(session) => session,
        Err(error) => {
            eprintln!("Foxhound automatic log could not be opened: {error:#}");
            return None;
        }
    };
    eprintln!("Foxhound diagnostic log: {}", session.path.display());
    logging::record(format_args!(
        "session opened: schema=1 command={kind} pid={} file={}",
        std::process::id(),
        session.path.display()
    ));
    #[cfg(windows)]
    if kind == "run" && std::env::var_os("VICTORY_TIMER_LOG").is_none() {
        // Main calls this before starting runtime threads; Windows serializes
        // environment access. Respect an explicit opt-out.
        unsafe { std::env::set_var("VICTORY_TIMER_LOG", "1") };
    }
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let backtrace = std::backtrace::Backtrace::force_capture();
        logging::record_panic(format_args!("{info}\n{backtrace}"));
        previous(info);
    }));
    Some(session)
}

fn snapshot(phase: &str) {
    match victory_core::Config::load() {
        Ok(cfg) => {
            let cache = std::path::absolute(&cfg.cache_dir).unwrap_or(cfg.cache_dir);
            logging::record(format_args!(
                "{phase} paths: config={:?} game={:?} cache={} data={}",
                cfg.source,
                cfg.game_dir,
                cache.display(),
                cfg.data_dir.display()
            ));
            for name in [
                "known-pipelines.bin",
                "known-shaders.bin",
                "warm-done.txt",
                "warm-bad.txt",
                "early-pipelines.txt",
            ] {
                let path = cache.join("pipelines").join(name);
                match std::fs::metadata(&path) {
                    Ok(meta) => logging::record(format_args!(
                        "{phase} cache file: path={} bytes={} modified={:?}",
                        path.display(),
                        meta.len(),
                        meta.modified().ok()
                    )),
                    Err(error) => logging::record(format_args!(
                        "{phase} cache file unavailable: path={} error={error}",
                        path.display()
                    )),
                }
            }
        }
        Err(error) => logging::record(format_args!("{phase} configuration error: {error:#}")),
    }
}

impl Session {
    pub(crate) fn started(&self) {
        logging::record(format_args!(
            "session started: changeset=prison-cpu-memory-v1 command={} version={} os={} arch={} exe={:?} cwd={:?}",
            self.kind,
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
            std::env::consts::ARCH,
            std::env::current_exe().ok(),
            std::env::current_dir().ok()
        ));
        for key in [
            "VICTORY_CARD_AWAKE",
            "VICTORY_TITLE_PRIORITY_MAX",
            "VICTORY_FRAMEGEN",
            "VICTORY_SPLIT_SUBMIT",
            "VICTORY_PIPELINE_BOOK",
            "VICTORY_RUNNER_PROFILE",
            "VICTORY_RTX30_8GB",
            "VICTORY_RTX30_FPS",
            "VICTORY_PLACED_ORDER",
            "VICTORY_PLACED_READS",
            "VICTORY_TEXTURE_BLOCK_MB",
            "VICTORY_POOL_PACK",
            "VICTORY_HOST_WAVE",
            "VICTORY_LOG",
            "VICTORY_TIMER_LOG",
            "VICTORY_WAIT_DETAILS",
            "VICTORY_CARD_STEPS_PACK",
            "VICTORY_RELAY",
            "VICTORY_RELAY_COPY",
            "VICTORY_CARD_ALL",
            "VICTORY_WINDOWS_OWN",
        ] {
            logging::record(format_args!(
                "effective setting: {key}={:?}",
                std::env::var_os(key)
            ));
        }
        snapshot("start");
    }

    pub(crate) fn finish(&self, result: &Result<()>) {
        match result {
            Ok(()) => logging::record(format_args!(
                "session completed: command={} success=true",
                self.kind
            )),
            Err(error) => logging::record(format_args!(
                "session failed: command={} error={error:#}",
                self.kind
            )),
        }
        snapshot("end");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_launches_get_logs_but_pipeline_workers_and_help_do_not() {
        for name in KINDS {
            assert_eq!(kind(&[name.into()]), Some(name));
        }
        assert_eq!(kind(&["warm".into(), "--these".into(), "1,2".into()]), None);
        assert_eq!(kind(&["warm".into(), "--these=1,2".into()]), None);
        assert_eq!(kind(&["--help".into()]), None);
        assert_eq!(kind(&[]), None);
    }

    #[test]
    fn retention_only_removes_our_old_session_logs() {
        let dir = tempfile::tempdir().unwrap();
        for n in 0..24 {
            std::fs::write(dir.path().join(format!("foxhound-run-1000-{n}.log")), "old").unwrap();
        }
        let foreign = [
            "crashes.log",
            "notes.log",
            "foxhound-run-private.log",
            "foxhound-other-1-2.log",
        ];
        for name in foreign {
            std::fs::write(dir.path().join(name), "keep").unwrap();
        }
        let current = dir.path().join("foxhound-warm-2000-99.log");
        std::fs::write(&current, "current").unwrap();
        prune(dir.path(), &current, KEEP_LOGS).unwrap();
        let count = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .filter(|e| owned_log(&e.path()))
            .count();
        assert_eq!(count, KEEP_LOGS);
        assert_eq!(std::fs::read_to_string(current).unwrap(), "current");
        for name in foreign {
            assert_eq!(
                std::fs::read_to_string(dir.path().join(name)).unwrap(),
                "keep"
            );
        }
    }
}
