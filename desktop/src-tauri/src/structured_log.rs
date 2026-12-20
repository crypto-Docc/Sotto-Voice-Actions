//! Structured file logging.
//!
//! Writes JSONL log records to `<data dir>/logs/app.log` (see
//! [`crate::user_data::data_dir`]; the directory is overridable via
//! `SOTTO_LOG_DIR`). The redaction pass scrubs API keys
//! and bearer tokens out of every record so a leaked log file
//! doesn't expose credentials.
//!
//! Records are written in the background by a dedicated thread that
//! consumes an `mpsc::Sender<WriterMsg>`. The `log` crate's emit
//! hook bridges into this channel, so any `log::info!` / `log::warn!`
//! call anywhere in the codebase automatically lands in the file
//! without per-call site changes.
//!
//! That single consumer is also what makes rotation safe. The file grew
//! without a ceiling until [`RotatingWriter`] was added: nearly 17 MB of
//! `app.log` on a machine in ordinary daily use. Because only the writer
//! thread holds the handle, it can close, rename and reopen the file
//! without racing anyone — which Windows requires, since it refuses to
//! rename or delete a file that still has an open handle.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::history::RetentionPolicy;

/// Rotate once the active log passes this size. At `Info` the app writes
/// on the order of 5 MB per fortnight of daily use, so one archive covers
/// roughly that span.
const MAX_LOG_BYTES: u64 = 5 * 1024 * 1024;

/// How many rotated archives to keep besides the active file. Together
/// with the size limit this caps the logs directory at ~20 MB.
const KEEP_ROTATED: usize = 3;

#[derive(Debug, Clone, Serialize)]
struct LogRecord {
    ts: String,
    level: String,
    target: String,
    message: String,
    file: Option<String>,
    line: Option<u32>,
}

/// What the writer thread accepts. Clearing goes through the same channel
/// as records rather than touching the file directly, because the writer
/// owns both the handle and the byte counter — truncating from a command
/// thread would race the counter, and on Windows could not open the file
/// at all.
enum WriterMsg {
    Record(LogRecord),
    Retain(RetentionPolicy),
    /// Truncate the active log and drop the archives. Carries a channel the
    /// writer signals when it is done, so the caller can report the new
    /// size without racing the thread that produces it.
    Clear(mpsc::Sender<()>),
}

struct State {
    sender: mpsc::Sender<WriterMsg>,
}

static STATE: OnceLock<Arc<Mutex<Option<State>>>> = OnceLock::new();

fn state() -> &'static Arc<Mutex<Option<State>>> {
    STATE.get_or_init(|| Arc::new(Mutex::new(None)))
}

/// Install the file logger. Idempotent: a second call is a no-op.
/// Returns `Ok(())` on success, `Err(message)` if the log file
/// could not be opened.
pub fn install() -> Result<(), String> {
    let mut guard = crate::mutex_recover::lock(state());
    if guard.is_some() {
        return Ok(());
    }
    let dir = log_dir();
    fs::create_dir_all(&dir)
        .map_err(|error| format!("create log dir {}: {error}", dir.display()))?;
    let path = dir.join("app.log");
    let writer = RotatingWriter::open(path.clone(), MAX_LOG_BYTES, KEEP_ROTATED)
        .map_err(|error| format!("open log file {}: {error}", path.display()))?;
    let (sender, receiver) = mpsc::channel::<WriterMsg>();
    thread::Builder::new()
        .name("structured-log-writer".to_string())
        .spawn(move || run_writer(receiver, writer))
        .map_err(|error| format!("spawn log writer: {error}"))?;
    *guard = Some(State { sender });
    // Bridge `log` → our channel. Do not log while holding `guard`:
    // BridgeLogger::log needs the same non-reentrant lock.
    let _ = log::set_logger(&BridgeLogger).map_err(|error| format!("set logger: {error}"));
    log::set_max_level(log::LevelFilter::Info);
    Ok(())
}

/// Only the caller with a successfully loaded config can request pruning.
/// The writer serializes this with appends and rotation, off the calling thread.
pub(crate) fn apply_retention(policy: RetentionPolicy) {
    if policy.max_age_seconds <= 0 && policy.max_entries <= 0 {
        return;
    }
    if let Some(state) = crate::mutex_recover::lock(state()).as_ref() {
        let _ = state.sender.send(WriterMsg::Retain(policy));
    }
}

/// Truncate the active log and delete its archives.
///
/// Blocks until the writer thread confirms, so a caller that reports the
/// resulting size cannot read it before the work is done.
pub fn clear() {
    let (done, wait) = mpsc::channel::<()>();
    {
        // Scoped: holding this across `recv` would block every other
        // thread's `log::` call on the writer finishing.
        let guard = crate::mutex_recover::lock(state());
        let Some(state) = guard.as_ref() else {
            return;
        };
        if state.sender.send(WriterMsg::Clear(done)).is_err() {
            return;
        }
    }
    let _ = wait.recv();
}

/// Bytes on disk for the active log plus its archives — what the Help
/// screen shows next to "open logs folder".
pub fn logs_total_bytes() -> u64 {
    total_bytes(&log_dir().join("app.log"), KEEP_ROTATED)
}

/// Resolved by [`crate::debug::diagnostics_dir`] so the "open logs folder"
/// button cannot point somewhere other than where the log is written. The
/// two used to resolve the home directory independently and would diverge
/// as soon as `SOTTO_DATA_DIR` was set.
fn log_dir() -> PathBuf {
    crate::debug::diagnostics_dir()
}

fn run_writer(receiver: mpsc::Receiver<WriterMsg>, mut writer: RotatingWriter) {
    while let Ok(message) = receiver.recv() {
        match message {
            WriterMsg::Record(record) => {
                // Redact the message before writing. The redaction pass
                // catches API keys (sk-…, ghp_…), bearer tokens, and
                // `api_key=value` / `key: "value"` style assignments.
                let mut sanitised = record;
                sanitised.message = redact(&sanitised.message);
                if let Ok(serialised) = serde_json::to_string(&sanitised) {
                    writer.write_line(&serialised);
                }
            }
            WriterMsg::Retain(policy) => {
                if let Ok(now) = SystemTime::now().duration_since(UNIX_EPOCH) {
                    writer.retain(policy, now);
                }
            }
            WriterMsg::Clear(done) => {
                writer.clear();
                let _ = done.send(());
            }
        }
    }
    // Channel closed; final flush. The file is appended-mode, so
    // we don't need to re-open on the next process launch.
    writer.flush();
    log::debug!("log writer exiting ({})", writer.path.display());
}

/// Owns the log file and the byte counter that decides when to rotate.
///
/// Only the writer thread ever holds one, which is what makes the
/// close/rename/reopen cycle in [`Self::reopen_after`] safe.
struct RotatingWriter {
    /// `None` only after a reopen failed. Logging then stops quietly
    /// rather than taking the app down over a diagnostics feature.
    file: Option<fs::File>,
    path: PathBuf,
    /// Tracked in memory rather than by stat-ing the file per line.
    written: u64,
    limit: u64,
    keep: usize,
}

impl RotatingWriter {
    fn open(path: PathBuf, limit: u64, keep: usize) -> std::io::Result<Self> {
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        // Start from the real size. The file outlives the process, so
        // counting from zero would let every launch add another `limit`
        // before the first rotation.
        let written = file.metadata().map(|meta| meta.len()).unwrap_or(0);
        Ok(Self {
            file: Some(file),
            path,
            written,
            limit,
            keep,
        })
    }

    fn write_line(&mut self, line: &str) {
        let Some(file) = self.file.as_mut() else {
            return;
        };
        if writeln!(file, "{line}").is_err() {
            return;
        }
        // +1 for the newline `writeln!` added.
        self.written += line.len() as u64 + 1;
        if self.written >= self.limit {
            self.reopen_after(rotate_files);
        }
    }

    fn retain(&mut self, policy: RetentionPolicy, now: Duration) {
        if policy.max_age_seconds <= 0 && policy.max_entries <= 0 {
            return;
        }
        self.reopen_after(|path, keep| {
            // Best effort. Never log a failure back into this same queue.
            let _ = prune_logs(path, keep, policy, now);
        });
    }

    /// Truncate the active log and delete the archives.
    fn clear(&mut self) {
        self.reopen_after(|path, keep| {
            let _ = fs::remove_file(path);
            remove_archives(path, keep);
        });
    }

    fn flush(&mut self) {
        if let Some(file) = self.file.as_mut() {
            let _ = file.flush();
        }
    }

    /// Close the file, run `action` on the now-free path and resume appending.
    ///
    /// The close is not optional on Windows: `fs::rename` and
    /// `fs::remove_file` both fail with a sharing violation while a handle
    /// to the file is open.
    fn reopen_after(&mut self, action: impl FnOnce(&Path, usize)) {
        if let Some(mut file) = self.file.take() {
            let _ = file.flush();
            // Dropped here, before `action` touches the path.
        }
        action(&self.path, self.keep);
        self.file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .ok();
        self.written = self
            .file
            .as_ref()
            .and_then(|file| file.metadata().ok())
            .map_or(0, |meta| meta.len());
    }
}

// The writer emits UTC in a fixed-width format. Compare those timestamps
// directly, preserving damaged lines rather than guessing their age.
fn log_timestamp(line: &[u8]) -> Option<[u8; 24]> {
    #[derive(serde::Deserialize)]
    struct Stamp<'a> {
        ts: &'a str,
    }
    let ts = serde_json::from_slice::<Stamp<'_>>(line)
        .ok()?
        .ts
        .as_bytes();
    let mut key = *b"0000-00-00T00:00:00.000Z";
    match ts.len() {
        20 if ts[19] == b'Z' => key[..19].copy_from_slice(&ts[..19]),
        24 => key.copy_from_slice(ts),
        _ => return None,
    }
    for (&byte, &expected) in key.iter().zip(b"0000-00-00T00:00:00.000Z") {
        if !(byte == expected || expected == b'0' && byte.is_ascii_digit()) {
            return None;
        }
    }
    let part = |i: usize| (key[i] - b'0') * 10 + key[i + 1] - b'0';
    let year = u32::from(part(0)) * 100 + u32::from(part(2));
    let days = match part(5) {
        2 if year.is_multiple_of(400) || (year.is_multiple_of(4) && !year.is_multiple_of(100)) => {
            29
        }
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        _ => return None,
    };
    ((1..=days).contains(&part(8)) && part(11) < 24 && part(14) < 60 && part(17) < 60)
        .then_some(key)
}

fn prune_logs(path: &Path, keep: usize, policy: RetentionPolicy, now: Duration) -> io::Result<()> {
    let cutoff = if policy.max_age_seconds > 0 {
        now.checked_sub(Duration::from_secs(policy.max_age_seconds as u64))
            .map(format_log_time)
    } else {
        None
    };
    let mut files = Vec::new();
    let mut retain = Vec::new();
    let mut candidates = Vec::new();
    // Oldest archive first: the later physical line wins timestamp ties.
    let paths = (1..=keep)
        .rev()
        .map(|i| archive_path(path, i))
        .chain(std::iter::once(path.to_path_buf()));
    for file in paths {
        match fs::symlink_metadata(&file) {
            Ok(meta) if meta.is_file() => {}
            Ok(_) => return Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        }
        let bytes = fs::read(&file)?;
        let start = retain.len();
        for line in bytes.split_inclusive(|&b| b == b'\n') {
            let mut keep_line = true;
            if let Some(ts) = log_timestamp(line) {
                if cutoff
                    .as_ref()
                    .is_some_and(|limit| ts.as_slice() <= limit.as_bytes())
                {
                    keep_line = false;
                } else if policy.max_entries > 0 {
                    candidates.push((ts, retain.len()));
                }
            } else if cutoff.is_some() || policy.max_entries > 0 {
                // An undated fragment cannot be proven to be within either bound.
                keep_line = false;
            }
            retain.push(keep_line);
        }
        files.push((file, bytes, start..retain.len()));
    }
    // One count budget across all files, even if the system clock moved.
    let limit = usize::try_from(policy.max_entries).unwrap_or(usize::MAX);
    if candidates.len() > limit {
        let excess = candidates.len() - limit;
        let (discard, _, _) = candidates.select_nth_unstable(excess);
        for &(_, index) in discard.iter() {
            retain[index] = false;
        }
    }
    for (file, bytes, range) in files {
        let flags = &retain[range];
        if !flags.contains(&false) {
            continue;
        }
        if file != path && !flags.contains(&true) {
            fs::remove_file(file)?;
            continue;
        }
        let mut replacement =
            tempfile::NamedTempFile::new_in(file.parent().unwrap_or(Path::new(".")))?;
        {
            let mut output = io::BufWriter::new(&mut replacement);
            for (line, &keep_line) in bytes.split_inclusive(|&b| b == b'\n').zip(flags) {
                if keep_line {
                    output.write_all(line)?;
                }
            }
            output.flush()?;
        }
        replacement.persist(&file).map_err(|error| error.error)?;
    }
    Ok(())
}

/// Shift `app.log` into `app.log.1`, pushing existing archives one step
/// down and dropping whatever falls past `keep`.
///
/// Only valid with the log file closed — see [`RotatingWriter::reopen_after`].
fn rotate_files(path: &Path, keep: usize) {
    if keep == 0 {
        let _ = fs::remove_file(path);
        return;
    }
    // No need to delete the archive falling off the end first: `fs::rename`
    // replaces an existing destination on every platform we ship, Windows
    // included (it maps to `MoveFileEx` with `MOVEFILE_REPLACE_EXISTING`).
    for index in (1..keep).rev() {
        let _ = fs::rename(archive_path(path, index), archive_path(path, index + 1));
    }
    let _ = fs::rename(path, archive_path(path, 1));
}

fn remove_archives(path: &Path, keep: usize) {
    for index in 1..=keep {
        let _ = fs::remove_file(archive_path(path, index));
    }
}

/// `app.log` + 2 → `app.log.2`. A suffix rather than a replaced extension,
/// so the archives sort next to the active file and stay obviously related
/// to it.
fn archive_path(path: &Path, index: usize) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{index}"));
    path.with_file_name(name)
}

fn total_bytes(path: &Path, keep: usize) -> u64 {
    std::iter::once(path.to_path_buf())
        .chain((1..=keep).map(|index| archive_path(path, index)))
        .filter_map(|candidate| fs::metadata(candidate).ok())
        .map(|meta| meta.len())
        .sum()
}

/// Best-effort redaction of common credential shapes. The set is
/// deliberately conservative: false positives (a literal
/// `sk-test-...` showing up in a non-secret log line) are
/// acceptable; false negatives (a real key slipping through) are
/// not.
pub fn redact(input: &str) -> String {
    let mut output = input.to_string();
    for pattern in crate::redaction::REDACT_PATTERNS.iter() {
        // Replace with a stable placeholder so the rest of the
        // log line stays useful.
        output = pattern.replace_all(&output, "[REDACTED]").into_owned();
    }
    output
}

struct BridgeLogger;

impl log::Log for BridgeLogger {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.level() <= current_level()
    }

    fn log(&self, record: &log::Record<'_>) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let guard = crate::mutex_recover::lock(state());
        let Some(state) = guard.as_ref() else { return };
        let payload = LogRecord {
            ts: chrono_like_now(),
            level: record.level().to_string(),
            target: record.target().to_string(),
            message: format!("{}", record.args()),
            file: record.file().map(str::to_string),
            line: record.line(),
        };
        // Best-effort: the writer thread is the single consumer
        // and never returns Err, so a full channel just means
        // we're shutting down.
        let _ = state.sender.send(WriterMsg::Record(payload));
    }

    fn flush(&self) {}
}

/// UTC timestamp, RFC 3339.
///
/// The date part used to be computed with approximate month and year
/// lengths, which put every log line on the wrong day — fine while the
/// logs were only ever read by whoever produced them, useless the moment
/// someone sends you a log and says "it broke on Tuesday".
/// `stats::days_to_ymd` is the real civil-date conversion, already in the
/// codebase for the daily-stats keys.
fn chrono_like_now() -> String {
    let duration = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    format_log_time(duration)
}

fn format_log_time(duration: Duration) -> String {
    let total_seconds = duration.as_secs();
    let (year, month, day) = crate::stats::days_to_ymd((total_seconds / 86_400) as i64);
    let seconds_today = total_seconds % 86_400;
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        year,
        month,
        day,
        seconds_today / 3600,
        (seconds_today / 60) % 60,
        seconds_today % 60,
        duration.subsec_millis()
    )
}

/// Raise or lower the level at which records are kept. Called at startup
/// once config is readable, and again whenever the setting changes.
pub fn set_level(level: log::LevelFilter) {
    MAX_LEVEL.store(level as usize, std::sync::atomic::Ordering::Relaxed);
    log::set_max_level(level);
}

fn current_level() -> log::LevelFilter {
    match MAX_LEVEL.load(std::sync::atomic::Ordering::Relaxed) {
        0 => log::LevelFilter::Off,
        1 => log::LevelFilter::Error,
        2 => log::LevelFilter::Warn,
        4 => log::LevelFilter::Debug,
        5 => log::LevelFilter::Trace,
        _ => log::LevelFilter::Info,
    }
}

/// Mirrors what `log::set_max_level` was last told. `log`'s own filter is
/// checked before `BridgeLogger::enabled`, but the logger has to agree with
/// it — otherwise raising the level would let records through the crate's
/// filter only to be dropped here.
static MAX_LEVEL: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(log::LevelFilter::Info as usize);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redact_masks_openai_compatible_provider_tokens() {
        for token in [
            "gsk_abcdefghijklmnopqrstuvwxyz0123",
            "xai-abcdefghijklmnopqrstuvwxyz0123",
            "hf_abcdefghijklmnopqrstuvwxyz0123",
        ] {
            let output = redact(&format!("provider rejected {token} (401)"));
            assert!(!output.contains("abcdefghijklmnop"), "got: {output}");
            assert!(output.ends_with("(401)"), "got: {output}");
        }
    }

    #[test]
    fn redact_masks_openai_keys() {
        let input = "request failed: sk-abcdefghijklmnop12345";
        let output = redact(input);
        assert!(output.contains("[REDACTED]"), "got: {output}");
        assert!(!output.contains("abcdefghijklmnop"));
    }

    #[test]
    fn redact_masks_anthropic_keys() {
        let input = "x-api-key: sk-ant-foobarbazqux12345";
        let output = redact(input);
        assert!(output.contains("[REDACTED]"));
        assert!(!output.contains("foobarbazqux"));
    }

    #[test]
    fn redact_masks_bearer_tokens() {
        let input = "Authorization: Bearer abcdef1234567890";
        let output = redact(input);
        assert!(output.contains("[REDACTED]"));
        assert!(!output.contains("abcdef1234567890"));
    }

    #[test]
    fn redact_masks_json_style_keys() {
        let input = r#"{"api_key": "sk-secret1234567890", "model": "haiku"}"#;
        let output = redact(input);
        assert!(output.contains("[REDACTED]"), "got: {output}");
        assert!(!output.contains("sk-secret1234567890"));
    }

    #[test]
    fn redact_leaves_unrelated_strings_intact() {
        let input = "level=info, message=\"model loaded: haiku\"";
        let output = redact(input);
        assert_eq!(output, input);
    }

    /// `app.log` with the given text, in `dir`.
    fn write_log(dir: &Path, name: &str, contents: &str) -> PathBuf {
        let path = dir.join(name);
        fs::write(&path, contents).unwrap();
        path
    }

    fn read_log(path: &Path) -> String {
        fs::read_to_string(path).unwrap_or_default()
    }

    fn sample(ms: u64, message: &str) -> String {
        let ts = format_log_time(Duration::from_millis(ms));
        format!("{{\"ts\":\"{ts}\",\"message\":\"{message}\"}}\n")
    }

    #[test]
    fn retention_is_global_by_timestamp_and_later_lines_win_ties() {
        let dir = tempfile::tempdir().unwrap();
        let now = Duration::from_secs(100);
        let newest = sample(99_001, "newest in an archive");
        let tie = sample(99_000, "later tie");
        let path = write_log(dir.path(), "app.log", &(sample(10, "expired") + &tie));
        let archive = write_log(
            dir.path(),
            "app.log.1",
            &(newest.clone() + &sample(99_000, "earlier tie")),
        );
        let oldest = write_log(dir.path(), "app.log.3", &sample(100, "old"));
        let unrelated = write_log(dir.path(), "other.log", "untouched");
        let policy = RetentionPolicy {
            max_age_seconds: 30,
            max_entries: 2,
        };
        let mut writer = RotatingWriter::open(path.clone(), 4096, 3).unwrap();
        writer.retain(policy, now);
        assert_eq!(read_log(&archive), newest);
        assert_eq!(read_log(&path), tie);
        assert!(!oldest.exists());
        assert_eq!(read_log(&unrelated), "untouched");
        assert_eq!(writer.written, tie.len() as u64);
        writer.write_line("next");
        assert_eq!(read_log(&path), tie + "next\n");
    }

    #[test]
    fn age_expires_at_the_boundary_and_drops_unreadable_records() {
        let dir = tempfile::tempdir().unwrap();
        let unknown = "truncated\n{\"ts\":\"2025-02-30T16:00:00.000Z\"}\n";
        let keep = sample(90_501, "recent") + &sample(95_000, "later");
        let original = sample(90_499, "expired") + &sample(90_500, "boundary") + unknown + &keep;
        let path = write_log(dir.path(), "app.log", &original);
        let mut writer = RotatingWriter::open(path.clone(), 4096, 3).unwrap();
        let now = Duration::from_millis(100_500);
        writer.retain(
            RetentionPolicy {
                max_age_seconds: 0,
                max_entries: 0,
            },
            now,
        );
        assert_eq!(read_log(&path), original);
        writer.retain(
            RetentionPolicy {
                max_age_seconds: 10,
                max_entries: 0,
            },
            now,
        );
        assert_eq!(read_log(&path), keep);
    }

    #[test]
    fn count_only_runs_in_order_with_appends_and_retains_rotation_limit() {
        let dir = tempfile::tempdir().unwrap();
        let last = sample(1_000, "older than any default");
        let path = write_log(dir.path(), "app.log", &(sample(0, "first") + &last));
        let mut writer = RotatingWriter::open(path.clone(), last.len() as u64 + 2, 3).unwrap();
        writer.retain(
            RetentionPolicy {
                max_age_seconds: 0,
                max_entries: 1,
            },
            Duration::from_secs(10_000_000),
        );
        writer.write_line("x");
        assert_eq!(read_log(&archive_path(&path, 1)), last + "x\n");
        assert_eq!(writer.written, 0);
    }

    #[test]
    fn invalid_archive_aborts_retention_before_replacing_any_file() {
        let dir = tempfile::tempdir().unwrap();
        let original = sample(0, "preserve");
        let path = write_log(dir.path(), "app.log", &original);
        let archive = write_log(dir.path(), "app.log.3", &original);
        fs::create_dir(archive_path(&path, 2)).unwrap();
        let mut writer = RotatingWriter::open(path.clone(), 4096, 3).unwrap();
        writer.retain(
            RetentionPolicy {
                max_age_seconds: 10,
                max_entries: 0,
            },
            Duration::from_secs(100),
        );
        assert_eq!(read_log(&path), original);
        assert_eq!(read_log(&archive), original);
    }

    #[test]
    fn rotation_moves_the_active_log_into_the_first_archive() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_log(dir.path(), "app.log", "oldest line\n");

        rotate_files(&path, 3);

        assert!(!path.exists(), "active log should have been renamed away");
        assert_eq!(read_log(&archive_path(&path, 1)), "oldest line\n");
    }

    #[test]
    fn rotation_shifts_existing_archives_one_step_down() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_log(dir.path(), "app.log", "current\n");
        write_log(dir.path(), "app.log.1", "previous\n");
        write_log(dir.path(), "app.log.2", "older\n");

        rotate_files(&path, 3);

        assert_eq!(read_log(&archive_path(&path, 1)), "current\n");
        assert_eq!(read_log(&archive_path(&path, 2)), "previous\n");
        assert_eq!(read_log(&archive_path(&path, 3)), "older\n");
    }

    #[test]
    fn rotation_drops_the_archive_pushed_past_keep() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_log(dir.path(), "app.log", "current\n");
        write_log(dir.path(), "app.log.1", "previous\n");
        write_log(dir.path(), "app.log.2", "older\n");
        write_log(dir.path(), "app.log.3", "oldest\n");

        rotate_files(&path, 3);

        // "oldest" fell off the end; nothing was kept beyond `keep`.
        assert!(!archive_path(&path, 4).exists());
        assert_eq!(read_log(&archive_path(&path, 3)), "older\n");
        assert_ne!(read_log(&archive_path(&path, 3)), "oldest\n");
    }

    #[test]
    fn rotation_leaves_unrelated_files_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_log(dir.path(), "app.log", "current\n");
        write_log(dir.path(), "sotto.db", "database\n");
        write_log(dir.path(), "other.log", "someone else\n");

        rotate_files(&path, 3);

        assert_eq!(read_log(&dir.path().join("sotto.db")), "database\n");
        assert_eq!(read_log(&dir.path().join("other.log")), "someone else\n");
    }

    #[test]
    fn writer_rotates_once_the_limit_is_passed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app.log");
        let limit = 64u64;
        let mut writer = RotatingWriter::open(path.clone(), limit, 3).unwrap();

        // One line at the limit rotates; the short line after it does not,
        // so the archive holds exactly the first write.
        let long = "a".repeat(limit as usize - 1);
        writer.write_line(&long);
        writer.write_line("after rotation");
        writer.flush();

        assert_eq!(read_log(&archive_path(&path, 1)), format!("{long}\n"));
        assert_eq!(read_log(&path), "after rotation\n");
    }

    #[test]
    fn writer_appends_without_rotating_below_the_limit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app.log");
        let mut writer = RotatingWriter::open(path.clone(), 1024, 3).unwrap();

        writer.write_line("one");
        writer.write_line("two");
        writer.flush();

        assert!(!archive_path(&path, 1).exists(), "should not have rotated");
        assert_eq!(read_log(&path), "one\ntwo\n");
    }

    #[test]
    fn writer_counts_bytes_already_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        // A file left by a previous process run, already at the limit.
        let path = write_log(dir.path(), "app.log", &"x".repeat(64));
        let mut writer = RotatingWriter::open(path.clone(), 64, 3).unwrap();

        writer.write_line("one more line");
        writer.flush();

        // Counting from zero instead would have let this launch add
        // another full limit before rotating.
        assert!(
            archive_path(&path, 1).exists(),
            "should have rotated at once"
        );
    }

    #[test]
    fn clearing_empties_the_active_log_and_drops_archives() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app.log");
        write_log(dir.path(), "app.log.1", "previous\n");
        write_log(dir.path(), "app.log.2", "older\n");
        let mut writer = RotatingWriter::open(path.clone(), 1024, 3).unwrap();
        writer.write_line("before clearing");

        writer.clear();
        writer.write_line("after clearing");
        writer.flush();

        assert_eq!(read_log(&path), "after clearing\n");
        assert!(!archive_path(&path, 1).exists());
        assert!(!archive_path(&path, 2).exists());
    }

    #[test]
    fn total_bytes_sums_the_active_log_and_its_archives() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_log(dir.path(), "app.log", "12345");
        write_log(dir.path(), "app.log.1", "123");
        write_log(dir.path(), "app.log.2", "12");

        assert_eq!(total_bytes(&path, 3), 10);
    }

    #[test]
    fn total_bytes_ignores_files_that_are_not_ours() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_log(dir.path(), "app.log", "12345");
        write_log(dir.path(), "recordings.wav", &"x".repeat(4096));

        assert_eq!(total_bytes(&path, 3), 5);
    }
}
