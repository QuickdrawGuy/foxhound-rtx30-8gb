//! `victory warm`: host pipelines made ahead of a run (`known_pipelines`), in
//! processes of their own: a compiler that crashes or hangs costs one pipeline.

use std::collections::{HashSet, VecDeque};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use victory_hle::known_pipelines as known;
use crate::warm_protocol::{Receipts, completion_stamp};

/// Pipelines a process makes before another takes its place: the compiler's
/// and the translations' memory goes with it.
const AT_ONCE: usize = 40;
/// A pipeline that takes longer is taken for one the compiler hangs on.
const LONGEST: Duration = Duration::from_secs(180);

/// As the runs count one that takes long.
const SLOW_MS: f64 = 1000.0;

fn folder() -> Result<PathBuf> {
    let cfg = victory_core::Config::load()?;
    cfg.cache_subdir("pipelines")
}

pub fn run(jobs: Option<usize>, limit: Option<usize>, again: bool, used: bool, these: Option<String>, progress: bool) -> Result<()> {
    let dir = folder()?;
    if let Some(these) = these {
        return make(&dir, &these);
    }
    if progress { println!("Pipeline recording check: 0/1"); }
    let began = Instant::now();
    victory_hle::known_pipelines::use_translations(dir.with_file_name("shaders"));
    let fingerprint = known::fingerprint();
    let stamp = completion_stamp(&fingerprint);
    let done_file = dir.join("warm-done.txt");
    let bad_file = dir.join("warm-bad.txt");
    let keys = known::keys(&dir);
    victory_core::logging::record(format_args!("pipeline warm-up input: cache={} known={} fingerprint={fingerprint} used_only={used} again={again} limit={limit:?}", dir.display(), keys.len()));
    if keys.is_empty() {
        victory_core::logging::record(format_args!("pipeline warm-up has zero recorded descriptions; this is distinct from zero newly built pipelines in an already warm cache"));
        println!("0 pipelines recorded in {}", dir.display());
        println!("No recorded graphics/compute pipeline descriptions are available to build. Play with this runner first, then pre-cache again; VICTORY_PIPELINE_BOOK=1 records them during gameplay.");
        anyhow::bail!("no recorded host pipeline descriptions in {}; the shader cache is separate. The diagnostic log records the actual cache paths", dir.display());
    }
    let listed = std::fs::read_to_string(&done_file).unwrap_or_default();
    let mut done: HashSet<&str> = HashSet::new();
    for line in listed.lines() {
        if let Some((of, key)) = line.split_once(' ')
            && of == stamp
        {
            done.insert(key);
        }
    }
    let bad = std::fs::read_to_string(&bad_file).unwrap_or_default();
    let bad: HashSet<&str> = bad.lines().filter_map(|l| l.split(' ').next()).collect();
    let early = std::fs::read_to_string(dir.join("early-pipelines.txt")).unwrap_or_default();
    let early: HashSet<&str> = early.lines().collect();
    // Those earlier runs drew with first, the others in no order (by key).
    let mut all: Vec<usize> = (0..keys.len())
        .filter(|&n| {
            let key = keys[n].as_str();
            (again || !done.contains(key)) && !bad.contains(key) && (!used || early.contains(key))
        })
        .collect();
    all.sort_by_key(|&n| (!early.contains(keys[n].as_str()), &keys[n]));
    let eligible = all.len();
    all.truncate(limit.unwrap_or(usize::MAX));
    let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
    let jobs = jobs.unwrap_or(cores * 2 / 3).max(1);
    victory_core::logging::record(format_args!("pipeline warm-up plan: known={} matching_done_entries={} blacklisted_entries={} used_list_entries={} eligible_before_limit={eligible} to_build={} workers={jobs}", keys.len(), done.len(), bad.len(), early.len(), all.len()));
    println!(
        "{} pipelines known, {} made before ({fingerprint}), {} bad; {} to make, {jobs} processes",
        keys.len(),
        done.len(),
        bad.len(),
        all.len()
    );
    if all.is_empty() {
        let relevant: Vec<_> = keys.iter().filter(|key| !used || early.contains(key.as_str())).collect();
        let previous = relevant.iter().filter(|key| done.contains(key.as_str())).count();
        if progress && previous > 0 {
            println!("Host pipelines previously built: {previous}/{}", relevant.len());
        }
        anyhow::ensure!((previous > 0 && previous == relevant.len()) || limit == Some(0), "no eligible host pipelines; known={}, blacklisted={}, used_list={}", keys.len(), bad.len(), early.len());
        return Ok(());
    }
    if progress { println!("Host pipelines built: 0/{}", all.len()); }
    let chunks: Vec<&[usize]> = all.chunks(AT_ONCE).collect();
    let next = AtomicUsize::new(0);
    let state = Mutex::new(State::default());
    let stopped = AtomicBool::new(false);
    let done_out = Mutex::new(std::fs::OpenOptions::new().create(true).append(true).open(&done_file)?);
    // (Read back by the runs: these are made beside the others, not before.)
    let slow_out = Mutex::new(std::fs::OpenOptions::new().create(true).append(true).open(dir.join("slow-pipelines.txt"))?);
    let bad_out = Mutex::new(std::fs::OpenOptions::new().create(true).append(true).open(&bad_file)?);
    std::thread::scope(|s| {
        for _ in 0..jobs.min(chunks.len()) {
            s.spawn(|| {
                while let Some(&chunk) = chunks.get(next.fetch_add(1, Ordering::Relaxed)) {
                    if stopped.load(Ordering::Acquire) { break; }
                    let mut rest = chunk;
                    while !rest.is_empty() {
                        if stopped.load(Ordering::Acquire) { break; }
                        let outcome = child(rest, |n, ms, there| {
                            if ms >= SLOW_MS {
                                let _ = writeln!(lock(&slow_out), "\n{} {ms:.0}", keys[n]);
                            }
                            let mut state = lock(&state);
                            state.times.push(ms);
                            state.refused += usize::from(!there);
                            let count = state.times.len();
                            if count == 1 || count.is_multiple_of(1000) || state.last_progress.is_none_or(|last| last.elapsed() >= Duration::from_secs(1)) {
                                println!("{count} of {}, {:.0} s", all.len(), began.elapsed().as_secs_f64());
                                if progress { println!("Host pipelines built: {}/{}", count - state.refused, all.len()); }
                                state.last_progress = Some(Instant::now());
                                victory_core::logging::record(format_args!("pipeline warm-up progress: completed={count} planned={} elapsed_s={:.1}", all.len(), began.elapsed().as_secs_f64()));
                            }
                            // Refused creations are not completed pipelines. Leave
                            // them pending so another pass can retry them.
                            if there && let Err(error) = writeln!(lock(&done_out), "{stamp} {}", keys[n]) {
                                state.error.get_or_insert_with(|| format!("saving pipeline completion: {error}"));
                                stopped.store(true, Ordering::Release);
                            }
                            drop(state);
                        });
                        let (made, ended) = match outcome {
                            Ok(outcome) => outcome,
                            Err(error) => {
                                lock(&state).error.get_or_insert_with(|| error.to_string());
                                stopped.store(true, Ordering::Release);
                                break;
                            }
                        };
                        rest = &rest[made.min(rest.len())..];
                        match (ended, rest.split_first()) {
                            (Some(why), Some((&n, after))) => {
                                // The one it was at.
                                println!("pipeline {n} {}: {why}", keys[n]);
                                victory_core::logging::record(format_args!("pipeline worker failed: index={n} key={} reason={why}", keys[n]));
                                if let Err(error) = writeln!(lock(&bad_out), "{} {why}", keys[n]) {
                                    lock(&state).error.get_or_insert_with(|| format!("saving failed pipeline: {error}"));
                                    stopped.store(true, Ordering::Release);
                                }
                                lock(&state).crashed += 1;
                                rest = after;
                            }
                            _ => break,
                        }
                    }
                }
            });
        }
    });
    let State { mut times, refused, crashed, error, .. } = state.into_inner().unwrap_or_else(|e| e.into_inner());
    let built = times.len().saturating_sub(refused);
    victory_core::logging::record(format_args!("pipeline warm-up result: planned={} completed={} host_pipelines={} refused={refused} worker_failures={crashed} elapsed_s={:.1}", all.len(), times.len(), times.len().saturating_sub(refused), began.elapsed().as_secs_f64()));
    times.sort_by(f64::total_cmp);
    let at = |q: f64| times.get((times.len() as f64 * q) as usize).copied().unwrap_or(0.0);
    println!(
        "{} made in {:.0} s ({refused} have no host pipeline, {crashed} ended their process); ms each: median {:.1}, p90 {:.1}, p99 {:.1}, most {:.0}, sum {:.0} s",
        times.len(),
        began.elapsed().as_secs_f64(),
        at(0.5),
        at(0.9),
        at(0.99),
        times.last().copied().unwrap_or(0.0),
        times.iter().sum::<f64>() / 1e3
    );
    if progress { println!("Host pipelines built: {built}/{}", all.len()); }
    if let Some(error) = error { anyhow::bail!("pipeline pre-cache stopped after {built} builds: {error}"); }
    anyhow::ensure!(refused == 0 && crashed == 0 && times.len() == all.len(),
        "pipeline pre-cache incomplete: {built} host pipelines built, {refused} refused, {crashed} compiler failures; successful builds are retained");
    Ok(())
}

#[derive(Default)]
struct State {
    times: Vec<f64>,
    refused: usize,
    crashed: usize,
    error: Option<String>,
    last_progress: Option<Instant>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Has a process make `these`; how many it made, and how it ended if not well.
fn child(these: &[usize], mut each: impl FnMut(usize, f64, bool)) -> Result<(usize, Option<String>)> {
    let list: Vec<String> = these.iter().map(usize::to_string).collect();
    let spawned = std::env::current_exe().and_then(|exe| {
        #[cfg(windows)]
        use std::os::windows::process::CommandExt;
        #[cfg(windows)]
        const IDLE_PRIORITY_CLASS: u32 = 0x40;
        let mut command = Command::new(exe);
        command.args(["warm", "--these", &list.join(",")])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        command.creation_flags(IDLE_PRIORITY_CLASS);
        command.spawn()
    });
    let mut process = match spawned {
        Ok(process) => process,
        Err(error) => {
            victory_core::logging::record(format_args!("pipeline worker could not start: requested={} error={error}", these.len()));
            return Err(error).context("starting pipeline worker");
        }
    };
    let Some(out) = process.stdout.take() else {
        victory_core::logging::record(format_args!("pipeline worker stdout was not available"));
        let _ = process.kill();
        let _ = process.wait();
        anyhow::bail!("pipeline worker stdout was not available");
    };
    let stderr = process.stderr.take();
    let process = Mutex::new(process);
    let (heard, over) = (Mutex::new(Instant::now()), AtomicBool::new(false));
    let hung = AtomicBool::new(false);
    let mut receipts = Receipts::new(these);
    let mut protocol_error = None;
    let mut refused = 0;
    let stderr_tail = std::thread::scope(|s| {
        // Drain stderr concurrently so diagnostics can never fill a worker's pipe.
        // Only keep a bounded tail, written to the parent log on a failed/incomplete batch.
        let errors = s.spawn(move || {
            let mut tail = VecDeque::new();
            if let Some(stderr) = stderr {
                for bytes in BufReader::new(stderr).split(b'\n').map_while(Result::ok) {
                    tail.push_back(String::from_utf8_lossy(&bytes).chars().take(4096).collect::<String>());
                    if tail.len() > 32 { tail.pop_front(); }
                }
            }
            tail
        });
        let watchdog = s.spawn(|| {
            loop {
                std::thread::park_timeout(Duration::from_millis(500));
                if over.load(Ordering::Acquire) {
                    return;
                }
                if lock(&heard).elapsed() > LONGEST {
                    hung.store(true, Ordering::Relaxed);
                    let _ = lock(&process).kill();
                    return;
                }
            }
        });
        for line in BufReader::new(out).lines() {
            let event = line.map_err(|error| error.to_string()).and_then(|line| {
                if line.starts_with("at ") || line.starts_with("made ") { *lock(&heard) = Instant::now(); }
                receipts.line(&line)
            });
            match event {
                Ok(Some(made)) => {
                    refused += usize::from(!made.there);
                    each(made.index, made.ms, made.there);
                }
                Ok(None) => {}
                Err(error) => {
                    protocol_error = Some(error);
                    let _ = lock(&process).kill();
                    break;
                }
            }
        }
        over.store(true, Ordering::Release);
        watchdog.thread().unpark();
        errors.join().unwrap_or_default()
    });
    let status = lock(&process).wait();
    let well = status.as_ref().is_ok_and(|s| s.success());
    let made = receipts.completed();
    if !well || made != these.len() || refused > 0 {
        victory_core::logging::record(format_args!("pipeline worker batch: requested={} completed={made} refused={refused} status={status:?} hung={}", these.len(), hung.load(Ordering::Relaxed)));
        for line in stderr_tail {
            victory_core::logging::record(format_args!("pipeline worker stderr: {line}"));
        }
    }
    if let Some(error) = protocol_error { anyhow::bail!("{error}"); }
    let why = if hung.load(Ordering::Relaxed) {
        format!("hung for {} s", LONGEST.as_secs())
    } else {
        status.map_or_else(|e| e.to_string(), |s| format!("{s}"))
    };
    receipts.finish(well, why).map_err(anyhow::Error::msg)
}

/// What such a process does.
fn make(dir: &Path, these: &str) -> Result<()> {
    let these: Vec<usize> = these.split(',').map(|n| n.parse().context("--these")).collect::<Result<_>>()?;
    let cfg = victory_core::Config::load()?;
    victory_hle::known_pipelines::use_translations(cfg.cache_subdir("shaders")?);
    let mut out = std::io::stdout();
    known::make(dir, &these, |n, came| {
        let told = match came {
            None => writeln!(out, "at {n}"),
            Some((ms, there)) => writeln!(out, "made {n} {ms:.2} {}", u8::from(there)),
        };
        if told.and_then(|()| out.flush()).is_err() {
            // Whoever asked is gone.
            std::process::exit(1);
        }
    }).map_err(anyhow::Error::msg)?;
    // Without what a run's end does (nothing to save, the host's threads).
    let _ = out.flush();
    std::process::exit(0)
}
