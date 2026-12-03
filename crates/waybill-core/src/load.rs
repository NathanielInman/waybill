//! Reading the task list: one `task export`, and a look at which notes
//! exist. Read-only; nothing here changes the database.

use crate::clock::Zone;
use crate::config::Config;
use crate::model::{Rules, Snapshot};
use crate::task::Task;
use anyhow::{Context, bail};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;

pub(crate) fn command(cfg: &Config) -> anyhow::Result<Command> {
    let mut words = cfg.task.command.split_whitespace();
    let Some(program) = words.next() else {
        bail!("task.command is empty");
    };
    let mut c = Command::new(crate::paths::expand(program));
    c.args(words);
    // Quiet, no id renumbering as a side effect, and one JSON array.
    c.args([
        "rc.verbose=nothing",
        "rc.gc=off",
        "rc.confirmation=off",
        "rc.json.array=on",
    ]);
    Ok(c)
}

pub(crate) fn run(mut c: Command) -> anyhow::Result<String> {
    let out = c
        .output()
        .with_context(|| format!("could not run {:?}", c.get_program()))?;
    checked(&c, out)
}

/// The same, with `input` on the command's stdin.
pub(crate) fn run_with(mut c: Command, input: &str) -> anyhow::Result<String> {
    use std::io::Write;
    use std::process::Stdio;
    let mut child = c
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("could not run {:?}", c.get_program()))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(input.as_bytes())?;
    }
    let out = child.wait_with_output()?;
    checked(&c, out)
}

/// A command's output, or why it failed: Taskwarrior says some of its
/// reasons on stdout.
fn checked(c: &Command, out: std::process::Output) -> anyhow::Result<String> {
    if !out.status.success() {
        let said = [&out.stderr, &out.stdout]
            .map(|s| String::from_utf8_lossy(s).trim().to_string())
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("; ");
        let said = match (said.is_empty(), out.status.code()) {
            (false, _) => said,
            (true, Some(code)) => format!("exit status {code}, with nothing said"),
            (true, None) => "it was stopped".to_string(),
        };
        bail!("{:?} failed: {said}", c.get_program());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Every task Taskwarrior knows.
pub fn export(cfg: &Config) -> anyhow::Result<Vec<Task>> {
    let mut c = command(cfg)?;
    c.arg("export");
    crate::task::parse(&run(c)?).context("task export did not print the JSON Waybill reads")
}

/// One task as Taskwarrior exports it, every field kept.
pub(crate) fn export_raw(cfg: &Config, uuid: &str) -> anyhow::Result<serde_json::Value> {
    let mut c = command(cfg)?;
    c.args([uuid, "export"]);
    let all: Vec<serde_json::Value> = serde_json::from_str(&crate::task::printable(&run(c)?))
        .context("task export did not print the JSON Waybill reads")?;
    all.into_iter()
        .next()
        .with_context(|| format!("no task {uuid}"))
}

/// Taskwarrior's `data.location`.
pub fn data_dir(cfg: &Config) -> Option<PathBuf> {
    let mut c = command(cfg).ok()?;
    c.args(["_get", "rc.data.location"]);
    let out = run(c).ok()?;
    let dir = out.trim();
    (!dir.is_empty()).then(|| crate::paths::expand(dir))
}

/// A file that reading the list touches: SQLite's shared-memory index, or a
/// journal with nothing in it. Taking one for a change would have each
/// reader wake the others for as long as two are running.
pub fn reader_file(path: &Path) -> bool {
    let name = path.to_string_lossy();
    name.ends_with("-shm")
        || (name.ends_with("-wal") && std::fs::metadata(path).map_or(0, |m| m.len()) == 0)
}

/// The folder of `<uuid>.md` notes.
pub fn notes_dir(cfg: &Config) -> Option<PathBuf> {
    if cfg.notes.dir.trim().is_empty() {
        data_dir(cfg).map(|d| d.join("notes"))
    } else {
        Some(crate::paths::expand(&cfg.notes.dir))
    }
}

/// The uuids that have a note.
pub fn noted(dir: &Path) -> HashSet<String> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name();
            name.to_str()?.strip_suffix(".md").map(String::from)
        })
        .collect()
}

pub fn rules(cfg: &Config) -> Rules {
    Rules {
        hands: cfg.tags.hands.clone(),
        decision: cfg.tags.decision.clone(),
        alarm: cfg.tags.alarm.clone(),
        heads_up: cfg.tags.heads_up.clone(),
    }
}

/// The whole read: export, notes, model. A failure comes back as a snapshot
/// that says why, so the board has something to show.
pub fn snapshot(cfg: &Config, notes: Option<&Path>, now: i64, zone: Zone) -> Snapshot {
    match export(cfg) {
        Ok(tasks) => {
            let noted = notes.map(noted).unwrap_or_default();
            let mut snap = crate::model::build(&tasks, &noted, &rules(cfg), now, zone);
            crate::claim::apply(&mut snap, &crate::claim::list(), crate::claim::boot_time());
            if let Some(dir) = notes {
                crate::model::read_choices(&mut snap, |c| crate::act::read_note(dir, &c.uuid));
            }
            snap
        }
        Err(e) => Snapshot::failed(now, zone, format!("{e:#}")),
    }
}
