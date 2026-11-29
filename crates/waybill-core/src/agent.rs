//! The pick-up protocol, as functions: find the next task, start it under a
//! claim, log visits, finish it and say what that freed. The command line is
//! a thin layer over these, and the board uses the same ones, so an agent
//! and a click do exactly the same thing to the list.

use crate::act::{self, Change, NewTask};
use crate::claim::{self, Hold, HoldState};
use crate::clock::{HOUR, Zone, civil_from_days};
use crate::config::Config;
use crate::model::{Card, Lane, Outcome, Snapshot, Visit};
use crate::task::Task;
use anyhow::{Context, bail};
use serde::Serialize;
use std::path::PathBuf;

/// A config and where its notes live.
pub struct Desk {
    pub cfg: Config,
    pub notes: Option<PathBuf>,
    pub zone: Zone,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Named {
    pub uuid: String,
    pub title: String,
    pub project: String,
}

impl From<&Card> for Named {
    fn from(c: &Card) -> Named {
        Named {
            uuid: c.uuid.clone(),
            title: c.title.clone(),
            project: c.project.clone(),
        }
    }
}

/// Everything a session needs to begin work on a task.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Brief {
    pub uuid: String,
    pub title: String,
    pub project: String,
    pub priority: String,
    pub tags: Vec<String>,
    pub yours: bool,
    pub decision: bool,
    pub lane: Lane,
    /// How it closed, once it has.
    pub outcome: Option<Outcome>,
    /// The card a duplicate gave way to.
    pub dup_of: Option<Named>,
    /// The inline marker in code or docs that points at this task.
    pub reference: Option<String>,
    /// The note's path. Read it before touching code.
    pub note: Option<String>,
    pub has_note: bool,
    pub visits: Vec<Visit>,
    pub frees: Vec<Named>,
    pub waits_on: Vec<Named>,
    pub hold: Option<Hold>,
}

/// A start that `next` found abandoned and stopped.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Left {
    pub uuid: String,
    pub title: String,
    pub project: String,
    /// Who held it, when a claim said.
    pub was: String,
    pub why: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Next {
    /// The task to work, or nothing when no task is ready.
    pub task: Option<Brief>,
    pub started: bool,
    /// Abandoned starts that were stopped. Check each one's repo for
    /// leftover work before resuming it.
    pub cleared: Vec<Left>,
    /// Started more than twelve hours ago with a session that may still own
    /// them. Tell the user; do not stop them.
    pub long_running: Vec<Named>,
    /// How many other tasks are ready.
    pub ready: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Closed {
    pub task: Named,
    /// Tasks that waited only on this one and can start now.
    pub freed: Vec<Named>,
}

/// A task closed without being done.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Dropped {
    pub task: Named,
    pub outcome: Outcome,
    /// The task a duplicate gives way to.
    pub dup_of: Option<Named>,
    /// How it had closed before, when this reclassifies a closed task.
    pub was: Option<Outcome>,
    /// Tasks that waited only on this one. Each gets a visit saying what
    /// was dropped, so nobody builds on a plan that changed.
    pub freed: Vec<Named>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Asked {
    pub uuid: String,
    pub title: String,
    pub options: Vec<String>,
}

impl Desk {
    pub fn open(cfg: Config) -> Desk {
        let notes = crate::load::notes_dir(&cfg);
        Desk {
            cfg,
            notes,
            zone: Zone::Local,
        }
    }

    pub fn snapshot(&self, now: i64) -> anyhow::Result<Snapshot> {
        let snap = crate::load::snapshot(&self.cfg, self.notes.as_deref(), now, self.zone);
        match &snap.error {
            Some(e) => bail!("{e}"),
            None => Ok(snap),
        }
    }

    /// The user's name as visits write it: the first hands tag, capitalized.
    pub fn you(&self) -> String {
        let tag = self
            .cfg
            .tags
            .hands
            .first()
            .map(String::as_str)
            .unwrap_or("me");
        let mut chars = tag.chars();
        match chars.next() {
            Some(first) => first.to_uppercase().chain(chars).collect(),
            None => "Me".into(),
        }
    }

    pub fn brief(&self, snap: &Snapshot, c: &Card) -> Brief {
        let named = |uuids: &[String]| {
            uuids
                .iter()
                .filter_map(|u| snap.card(u))
                .map(Named::from)
                .collect()
        };
        Brief {
            uuid: c.uuid.clone(),
            title: c.title.clone(),
            project: c.project.clone(),
            priority: c.priority.to_string().trim().to_string(),
            tags: c.tags.clone(),
            yours: c.yours,
            decision: c.decision,
            lane: c.lane,
            outcome: c.outcome,
            dup_of: c.dup_of.as_deref().map(|u| match snap.card(u) {
                Some(d) => Named::from(d),
                None => Named {
                    uuid: u.to_string(),
                    title: String::new(),
                    project: String::new(),
                },
            }),
            reference: c.reference.clone(),
            note: self
                .notes
                .as_ref()
                .map(|d| act::note_path(d, &c.uuid).to_string_lossy().into_owned()),
            has_note: c.has_note,
            visits: c.visits.clone(),
            frees: named(&c.frees),
            waits_on: named(&c.waits_on),
            hold: c.hold.clone(),
        }
    }
}

/// Finds the one card `id` names: a full uuid, or the start of one.
pub fn resolve<'a>(snap: &'a Snapshot, id: &str) -> anyhow::Result<&'a Card> {
    let id = id.trim().to_ascii_lowercase();
    if id.len() < 6 || !id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') {
        bail!("{id:?} is not a task uuid; give the uuid or its first 8 characters");
    }
    let mut found = snap.cards.iter().filter(|c| c.uuid.starts_with(&id));
    match (found.next(), found.next()) {
        (Some(c), None) => Ok(c),
        (None, _) => bail!("no open or recent task starts with {id}"),
        (Some(_), Some(_)) => bail!("more than one task starts with {id}; give more of the uuid"),
    }
}

impl From<&Task> for Named {
    fn from(t: &Task) -> Named {
        Named {
            uuid: t.uuid.clone(),
            title: t.description.clone(),
            project: t.project.clone().unwrap_or_default(),
        }
    }
}

/// Finds the one task `id` names anywhere in the list, closed long ago
/// included: a full uuid, or the start of one.
pub fn resolve_task<'a>(tasks: &'a [Task], id: &str) -> anyhow::Result<&'a Task> {
    let id = id.trim().to_ascii_lowercase();
    if id.len() < 6 || !id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') {
        bail!("{id:?} is not a task uuid; give the uuid or its first 8 characters");
    }
    let mut found = tasks.iter().filter(|t| t.uuid.starts_with(&id));
    match (found.next(), found.next()) {
        (Some(t), None) => Ok(t),
        (None, _) => bail!("no task starts with {id}"),
        (Some(_), Some(_)) => bail!("more than one task starts with {id}; give more of the uuid"),
    }
}

fn in_project(card: &Card, filter: Option<&str>) -> bool {
    // A family name matches every project under it.
    filter.is_none_or(|f| crate::find::in_family(&card.project, f))
}

/// Searches the list: open tasks, and closed ones too with `closed`. One
/// export feeds both the search and the lanes it reports.
pub fn find(
    desk: &Desk,
    words: &[String],
    project: Option<&str>,
    closed: bool,
    now: i64,
) -> anyhow::Result<Vec<crate::find::Found>> {
    let tasks = crate::load::export(&desk.cfg)?;
    let noted = desk
        .notes
        .as_deref()
        .map(crate::load::noted)
        .unwrap_or_default();
    let snap = crate::model::build(
        &tasks,
        &noted,
        &crate::load::rules(&desk.cfg),
        now,
        desk.zone,
    );
    let note = |uuid: &str| {
        let dir = desk.notes.as_deref()?;
        noted
            .contains(uuid)
            .then(|| act::read_note(dir, uuid))
            .flatten()
    };
    Ok(crate::find::search(
        &tasks, &snap, note, words, project, closed,
    ))
}

/// What the roster's Send copies: the words that set a fresh session to
/// work through a project's ready lane on its own.
pub fn go_line(project: &str) -> String {
    format!(
        "Work the {project} project: run `waybill next --project {project}`, finish what it \
         hands you, and keep going until nothing is ready. When the work forks on a choice \
         that is mine, file it with `waybill ask` and move on to the next ready task instead \
         of asking me here."
    )
}

/// Clears abandoned starts, then picks the most urgent ready task and (unless
/// `peek`) starts it under a claim.
pub fn next(desk: &Desk, project: Option<&str>, peek: bool, now: i64) -> anyhow::Result<Next> {
    let snap = desk.snapshot(now)?;
    let mut cleared = Vec::new();
    let mut long_running = Vec::new();
    for c in snap.lane(Lane::Doing) {
        let Some(hold) = &c.hold else { continue };
        // The user's own starts are never stopped for them.
        if hold.state == HoldState::Stale && !c.yours {
            let why = if hold.who.is_empty() {
                "started before this machine last booted".to_string()
            } else {
                format!("the session that started it is gone ({})", hold.who)
            };
            if !peek {
                act::stop(&desk.cfg, &c.uuid)?;
                act::annotate(
                    &desk.cfg,
                    &c.uuid,
                    &format!("stopped: {why}; check its repo for leftover work before resuming"),
                )?;
                claim::remove(&c.uuid);
            }
            cleared.push(Left {
                uuid: c.uuid.clone(),
                title: c.title.clone(),
                project: c.project.clone(),
                was: hold.who.clone(),
                why,
            });
        } else {
            let last = c
                .visits
                .iter()
                .map(|v| v.at)
                .chain(c.started)
                .max()
                .unwrap_or(now);
            if now - last > 12 * HOUR {
                long_running.push(Named::from(c));
            }
        }
    }
    let ready: Vec<&Card> = snap
        .lane(Lane::Ready)
        .into_iter()
        .filter(|c| in_project(c, project))
        .collect();
    let Some(pick) = ready.first() else {
        return Ok(Next {
            task: None,
            started: false,
            cleared,
            long_running,
            ready: 0,
        });
    };
    let mut brief = desk.brief(&snap, pick);
    if !peek {
        act::start(&desk.cfg, &pick.uuid)?;
        let claim = claim::take(&pick.uuid, now);
        brief.lane = Lane::Doing;
        brief.hold = Some(claim::judge(now, Some((&claim, true)), None));
    }
    Ok(Next {
        task: Some(brief),
        started: !peek,
        cleared,
        long_running,
        ready: ready.len() - 1,
    })
}

/// Starts a named task under a claim. A task a live session holds is left
/// alone unless `take` says to take it over.
pub fn start(desk: &Desk, id: &str, take: bool, now: i64) -> anyhow::Result<Brief> {
    let snap = desk.snapshot(now)?;
    let card = resolve(&snap, id)?;
    if card.ended.is_some() {
        bail!("{:?} is already finished", card.title);
    }
    if let Some(hold) = card.hold.as_ref().filter(|h| h.state == HoldState::Held)
        && !take
    {
        bail!(
            "{:?} is held by {}; pass --take to take it over",
            card.title,
            hold.who
        );
    }
    if card.lane != Lane::Doing {
        act::start(&desk.cfg, &card.uuid)?;
    } else if take {
        act::annotate(&desk.cfg, &card.uuid, "taken over by another session")?;
    }
    let claim = claim::take(&card.uuid, now);
    let mut brief = desk.brief(&snap, card);
    brief.lane = Lane::Doing;
    brief.hold = Some(claim::judge(now, Some((&claim, true)), None));
    Ok(brief)
}

/// Stops a started task and drops its claim, with a line saying why.
pub fn stop(desk: &Desk, id: &str, why: Option<&str>, now: i64) -> anyhow::Result<Named> {
    let snap = desk.snapshot(now)?;
    let card = resolve(&snap, id)?;
    if card.lane != Lane::Doing {
        bail!("{:?} is not started", card.title);
    }
    if let Some(why) = why.filter(|w| !w.trim().is_empty()) {
        act::annotate(&desk.cfg, &card.uuid, why)?;
    }
    act::stop(&desk.cfg, &card.uuid)?;
    claim::remove(&card.uuid);
    Ok(Named::from(card))
}

/// Logs a visit and keeps the claim fresh.
pub fn visit(desk: &Desk, id: &str, text: &str, now: i64) -> anyhow::Result<Named> {
    let snap = desk.snapshot(now)?;
    let card = resolve(&snap, id)?;
    act::annotate(&desk.cfg, &card.uuid, text)?;
    claim::touch(&card.uuid, now);
    Ok(Named::from(card))
}

/// What `edit` changed, in words.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Edited {
    pub task: Named,
    pub changes: Vec<String>,
}

fn describe(c: &Change) -> String {
    match c {
        Change::Priority(' ') => "priority cleared".into(),
        Change::Priority(p) => format!("priority {p}"),
        Change::AddTag(t) => format!("+{t}"),
        Change::DropTag(t) => format!("-{t}"),
        Change::Wait(w) if w.is_empty() => "shown again".into(),
        Change::Wait(w) => format!("parked until {w}"),
        Change::Project(p) => format!("project {p}"),
        Change::Title(t) => format!(
            "title \"{}\"",
            t.split_whitespace().collect::<Vec<_>>().join(" ")
        ),
        Change::Ref(r) if r.is_empty() => "ref cleared".into(),
        Change::Ref(r) => format!("ref {r}"),
    }
}

/// Changes an open task's attributes, holding each change to the house
/// rules unless `force`, and logs a visit naming what changed.
pub fn edit(
    desk: &Desk,
    id: &str,
    changes: &[Change],
    force: bool,
    now: i64,
) -> anyhow::Result<Edited> {
    if changes.is_empty() {
        bail!("nothing to change: give --priority, --tag, --untag, --project, --title or --ref");
    }
    let snap = desk.snapshot(now)?;
    let card = resolve(&snap, id)?;
    if card.ended.is_some() {
        bail!("{:?} is already finished", card.title);
    }
    if !force {
        let problems: Vec<String> = changes
            .iter()
            .flat_map(|c| crate::lint::change(c, &desk.cfg))
            .map(|p| p.1)
            .collect();
        if !problems.is_empty() {
            bail!("{}; pass --force to change it anyway", problems.join("; "));
        }
    }
    act::modify(&desk.cfg, &card.uuid, changes)?;
    let words: Vec<String> = changes.iter().map(describe).collect();
    act::annotate(
        &desk.cfg,
        &card.uuid,
        &format!("edited: {}", words.join(", ")),
    )?;
    claim::touch(&card.uuid, now);
    let mut task = Named::from(card);
    if let Some(Change::Title(t)) = changes.iter().rev().find(|c| matches!(c, Change::Title(_))) {
        task.title = t.split_whitespace().collect::<Vec<_>>().join(" ");
    }
    if let Some(Change::Project(p)) = changes
        .iter()
        .rev()
        .find(|c| matches!(c, Change::Project(_)))
    {
        task.project = p.clone();
    }
    Ok(Edited {
        task,
        changes: words,
    })
}

/// What `note` did to a task's note.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Noted {
    pub task: Named,
    pub path: String,
    /// Whether the note file exists now.
    pub exists: bool,
    /// `set`, `appended`, or none when only looking.
    pub changed: Option<&'static str>,
    /// The note's text, when it exists.
    pub text: Option<String>,
}

/// How a note should change.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum NoteEdit<'a> {
    Look,
    Set(&'a str),
    Append(&'a str),
}

/// Looks at, replaces or adds to a task's note. A note that does not open
/// with a heading gets the card title as one, as `add` does.
pub fn note(desk: &Desk, id: &str, edit: NoteEdit, now: i64) -> anyhow::Result<Noted> {
    let dir = desk.notes.as_ref().context("there is no notes folder")?;
    let snap = desk.snapshot(now)?;
    let card = resolve(&snap, id)?;
    let headed = |text: &str| {
        if text.trim_start().starts_with('#') {
            text.to_string()
        } else {
            format!("# {}\n\n{}", card.title, text.trim_start())
        }
    };
    let changed = match edit {
        NoteEdit::Look => None,
        NoteEdit::Set(t) | NoteEdit::Append(t) if t.trim().is_empty() => {
            bail!("a note needs some words")
        }
        NoteEdit::Set(t) => {
            act::write_note(dir, &card.uuid, &headed(t))?;
            Some("set")
        }
        NoteEdit::Append(t) => {
            match act::read_note(dir, &card.uuid).filter(|n| !n.trim().is_empty()) {
                Some(_) => act::append_note(dir, &card.uuid, t)?,
                None => act::write_note(dir, &card.uuid, &headed(t))?,
            }
            Some("appended")
        }
    };
    if changed.is_some() {
        claim::touch(&card.uuid, now);
    }
    let text = act::read_note(dir, &card.uuid);
    Ok(Noted {
        task: Named::from(card),
        path: act::note_path(dir, &card.uuid)
            .to_string_lossy()
            .into_owned(),
        exists: text.is_some(),
        changed,
        text,
    })
}

/// Finishes a task, with an optional closing line, and says what that freed.
pub fn done(desk: &Desk, id: &str, text: Option<&str>, now: i64) -> anyhow::Result<Closed> {
    let snap = desk.snapshot(now)?;
    let card = resolve(&snap, id)?;
    if let Some(o) = card.outcome {
        bail!(
            "{:?} is already closed as {}",
            card.title,
            o.name().to_lowercase()
        );
    }
    if let Some(text) = text.filter(|t| !t.trim().is_empty()) {
        act::annotate(&desk.cfg, &card.uuid, text)?;
    }
    act::done(&desk.cfg, &card.uuid)?;
    claim::remove(&card.uuid);
    let freed = snap
        .cards
        .iter()
        .filter(|c| c.waits_on.len() == 1 && c.waits_on[0] == card.uuid)
        .map(Named::from)
        .collect();
    Ok(Closed {
        task: Named::from(card),
        freed,
    })
}

/// Closes a task without doing it, for one of [`Outcome::REASONS`], with an
/// optional closing line. It works on a task closed long ago too: a done
/// becomes a drop and keeps the day it closed, and a drop changes reason.
pub fn drop(
    desk: &Desk,
    id: &str,
    outcome: Outcome,
    dup_of: Option<&str>,
    text: Option<&str>,
    _now: i64,
) -> anyhow::Result<Dropped> {
    let tasks = crate::load::export(&desk.cfg)?;
    let t = resolve_task(&tasks, id)?;
    let was = Outcome::of(t);
    let other = dup_of.map(|d| resolve_task(&tasks, d)).transpose()?;
    if outcome == Outcome::Duplicate && other.is_none() {
        bail!("a duplicate needs the task it duplicates: --dup-of ID");
    }
    if was == Some(outcome)
        && (outcome != Outcome::Duplicate || t.dupof == other.map(|o| o.uuid.clone()))
    {
        bail!(
            "{:?} is already closed as {}",
            t.description,
            outcome.name().to_lowercase()
        );
    }
    // Refuse before the closing line is written, not halfway through.
    act::drop_fields_ready(&desk.cfg)?;
    if let Some(text) = text.filter(|t| !t.trim().is_empty()) {
        act::annotate(&desk.cfg, &t.uuid, text)?;
    }
    act::drop_task(
        &desk.cfg,
        &t.uuid,
        outcome,
        other.map(|o| o.uuid.as_str()),
        t.status == crate::task::Status::Deleted,
    )?;
    claim::remove(&t.uuid);

    let open = |u: &str| tasks.iter().any(|x| x.uuid == u && x.open());
    let freed: Vec<&Task> = if t.open() {
        tasks
            .iter()
            .filter(|x| x.open() && x.depends.contains(&t.uuid))
            .filter(|x| x.depends.iter().all(|d| *d == t.uuid || !open(d)))
            .collect()
    } else {
        vec![]
    };
    for f in &freed {
        let line = format!(
            "What this waited on was dropped as {}: {} {}",
            outcome.name().to_lowercase(),
            &t.uuid[..8.min(t.uuid.len())],
            t.description
        );
        act::annotate(&desk.cfg, &f.uuid, &line)?;
    }
    Ok(Dropped {
        task: Named::from(t),
        outcome,
        dup_of: other.map(Named::from),
        was,
        freed: freed.into_iter().map(Named::from).collect(),
    })
}

fn options_section(options: &[String]) -> String {
    let mut out = String::from("## Options\n\n");
    for o in options {
        out.push_str(&format!("- {}\n", o.trim()));
    }
    out
}

/// Files a new decision for the user: a task of theirs, tagged as a
/// decision, with its options in the note.
pub fn ask_new(
    desk: &Desk,
    mut new: NewTask,
    options: &[String],
    context: Option<&str>,
) -> anyhow::Result<Asked> {
    let dir = desk
        .notes
        .as_ref()
        .context("there is no notes folder to write the options in")?;
    for tag in [desk.cfg.tags.hands.first(), Some(&desk.cfg.tags.decision)]
        .into_iter()
        .flatten()
    {
        if !new.tags.contains(tag) {
            new.tags.push(tag.clone());
        }
    }
    let uuid = act::add(&desk.cfg, &new)?;
    let mut note = format!("# {}\n", new.title.trim());
    if let Some(c) = context.filter(|c| !c.trim().is_empty()) {
        note.push_str(&format!("\n{}\n", c.trim()));
    }
    if !options.is_empty() {
        note.push_str(&format!("\n{}", options_section(options)));
    }
    act::write_note(dir, &uuid, &note)?;
    Ok(Asked {
        uuid,
        title: new.title.trim().to_string(),
        options: options.to_vec(),
    })
}

/// Turns an existing task into a decision for the user.
pub fn ask_about(
    desk: &Desk,
    id: &str,
    options: &[String],
    context: Option<&str>,
    now: i64,
) -> anyhow::Result<Asked> {
    let dir = desk
        .notes
        .as_ref()
        .context("there is no notes folder to write the options in")?;
    let snap = desk.snapshot(now)?;
    let card = resolve(&snap, id)?;
    let mut changes = vec![Change::AddTag(desk.cfg.tags.decision.clone())];
    if let Some(hands) = desk.cfg.tags.hands.first() {
        changes.push(Change::AddTag(hands.clone()));
    }
    act::modify(&desk.cfg, &card.uuid, &changes)?;
    let mut section = String::new();
    if let Some(c) = context.filter(|c| !c.trim().is_empty()) {
        section.push_str(&format!("{}\n\n", c.trim()));
    }
    section.push_str(&options_section(options));
    act::append_note(dir, &card.uuid, &section)?;
    Ok(Asked {
        uuid: card.uuid.clone(),
        title: card.title.clone(),
        options: options.to_vec(),
    })
}

/// Records the user's ruling on a decision: a visit in their name, a
/// "Decided" section in the note, and the task handed back to the agents.
pub fn rule(desk: &Desk, id: &str, choice: &str, now: i64) -> anyhow::Result<Named> {
    let choice = choice.trim();
    if choice.is_empty() {
        bail!("a ruling needs some words");
    }
    let snap = desk.snapshot(now)?;
    let card = resolve(&snap, id)?;
    act::annotate(&desk.cfg, &card.uuid, &format!("{}: {choice}", desk.you()))?;
    if let Some(dir) = &desk.notes {
        let (y, m, d) = civil_from_days(desk.zone.day(now));
        act::append_note(
            dir,
            &card.uuid,
            &format!("## Decided {y:04}-{m:02}-{d:02}\n\n- {choice}\n"),
        )?;
    }
    let mut changes = vec![Change::DropTag(desk.cfg.tags.decision.clone())];
    changes.extend(desk.cfg.tags.hands.iter().cloned().map(Change::DropTag));
    act::modify(&desk.cfg, &card.uuid, &changes)?;
    Ok(Named::from(card))
}
