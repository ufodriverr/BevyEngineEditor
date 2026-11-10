//! Crash log: when the editor panics, the message, where it happened, the
//! last console lines and a backtrace go to `<project>/.editor/crash.log`,
//! and the next start says so in the Console (owner's test 3: "Loading Main
//! scene crashed editor. no idea why. So yeah cant provide more info").

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use bevy::prelude::*;

/// Console lines kept in the report.
const LAST_LINES: usize = 60;
const CRASH_FILE: &str = "crash.log";
/// Where the report of the previous run's crash is moved once it was reported.
const REPORTED_FILE: &str = "crash-previous.log";

/// Only the first panic is the cause; Bevy re-panics in the systems that ran
/// alongside it, and those reports would overwrite the useful one.
static WRITTEN: AtomicBool = AtomicBool::new(false);

fn editor_dir(project_dir: &Path) -> PathBuf {
    project_dir.join(".editor")
}

/// Install the panic hook (before the app runs). The default hook still
/// prints to the terminal after the report is written.
pub fn install(project_dir: &Path) {
    let path = editor_dir(project_dir).join(CRASH_FILE);
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        // A panic inside a script function is caught and reported by its
        // guard (`editor_runtime::script_guard`): not a crash.
        if editor_runtime::script_guard::note_guarded_panic(info) {
            return;
        }
        if !WRITTEN.swap(true, Ordering::SeqCst) {
            let _ = write_report(&path, info);
        }
        previous(info);
    }));
}

fn write_report(path: &Path, info: &std::panic::PanicHookInfo) -> std::io::Result<()> {
    let thread = std::thread::current().name().unwrap_or("unnamed").to_string();
    let mut text = format!("Bevy Editor crashed ({} UTC)\n\n{info}\n(thread '{thread}')\n\n", utc_now());
    text.push_str("Last console lines:\n");
    for line in last_console_lines(LAST_LINES) {
        text.push_str(&line);
        text.push('\n');
    }
    text.push_str("\nBacktrace:\n");
    text.push_str(&std::backtrace::Backtrace::force_capture().to_string());
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, text)
}

/// The console's last lines. `try_lock`: the panic may have happened while
/// the log buffer was locked (waiting would hang the crash).
fn last_console_lines(n: usize) -> Vec<String> {
    let Ok(buffer) = crate::log_capture::buffer().try_lock() else {
        return vec!["(the console was busy when the editor crashed)".into()];
    };
    let skip = buffer.entries.len().saturating_sub(n);
    buffer.entries.iter().skip(skip).map(|e| format!("{:9.2} {:5} {}", e.time, e.level, e.message)).collect()
}

/// Startup: a crash report from the previous run is announced in the
/// Console, then moved aside so it is announced once.
pub fn report_previous(project_dir: &Path) {
    let dir = editor_dir(project_dir);
    let crash = dir.join(CRASH_FILE);
    let Ok(text) = std::fs::read_to_string(&crash) else { return };
    let reported = dir.join(REPORTED_FILE);
    let kept = match std::fs::rename(&crash, &reported) {
        Ok(()) => reported,
        Err(_) => crash,
    };
    error!("The editor crashed last time: {}. The report is in {}", panic_summary(&text), kept.display());
}

/// The panic's message and place from a report ("panicked at file:line: message").
fn panic_summary(report: &str) -> String {
    let mut lines = report.lines().skip_while(|l| !l.starts_with("panicked at"));
    match (lines.next(), lines.next()) {
        (Some(place), Some(message)) => format!("{} ({})", message.trim(), place.trim_start_matches("panicked at ").trim_end_matches(':')),
        (Some(place), None) => place.to_string(),
        _ => report.lines().nth(2).unwrap_or("unknown panic").to_string(),
    }
}

/// "2026-11-08 17:42:05" (UTC; no date crate needed).
fn utc_now() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    format_utc(secs)
}

fn format_utc(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02}", rem / 3600, rem % 3600 / 60, rem % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_format_in_utc() {
        assert_eq!(format_utc(0), "1970-01-01 00:00:00");
        assert_eq!(format_utc(1_794_158_525), "2026-11-08 17:22:05");
        assert_eq!(format_utc(951_782_400), "2000-02-29 00:00:00");
    }

    #[test]
    fn the_summary_names_message_and_place() {
        let report = "Bevy Editor crashed (x UTC)\n\npanicked at crates\\editor\\src\\ui\\actions.rs:77:15:\nRequested resource EditorUiState does not exist\n(thread 'main')\n";
        assert_eq!(panic_summary(report), "Requested resource EditorUiState does not exist (crates\\editor\\src\\ui\\actions.rs:77:15)");
    }
}
