//! The whole protocol against a real `task` binary and a throwaway
//! database. Skipped when Taskwarrior is not installed.

use std::path::Path;
use waybill_core::act::{self, Change, NewTask};
use waybill_core::agent::{self, Desk};
use waybill_core::claim::{self, Claim, HoldState};
use waybill_core::clock::{self, Zone};
use waybill_core::config::Config;
use waybill_core::model::{Kind, Lane, Outcome};

fn desk(dir: &Path) -> Desk {
    std::fs::create_dir_all(dir.join("data")).unwrap();
    std::fs::write(
        dir.join("taskrc"),
        format!(
            "data.location={}\nuda.ref.type=string\nuda.ref.label=Ref\nnews.version=3.5.0\n",
            dir.join("data").display()
        ),
    )
    .unwrap();
    let mut cfg = Config::default();
    cfg.task.command = format!("task rc:{}", dir.join("taskrc").display());
    Desk {
        notes: Some(dir.join("data/notes")),
        cfg,
        zone: Zone::Local,
    }
}

#[test]
fn an_agent_and_a_person_work_a_list() {
    if std::process::Command::new("task")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("skipped: no task binary");
        return;
    }
    let dir = std::env::temp_dir().join(format!("waybill-e2e-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    // Claims go to a throwaway folder too.
    // SAFETY: this is the only test in the binary, so nothing else reads the
    // environment while it changes.
    unsafe { std::env::set_var("WAYBILL_RUNTIME_DIR", dir.join("run")) };
    let desk = desk(&dir);
    let cfg = &desk.cfg;
    let now = clock::now();

    let add = |title: &str, tags: &[&str], after: &[&str], priority: char| {
        act::add(
            cfg,
            &NewTask {
                title: title.into(),
                project: Some("storefront".into()),
                priority: Some(priority),
                tags: tags.iter().map(|t| t.to_string()).collect(),
                reference: Some("cart".into()),
                after: after.iter().map(|u| u.to_string()).collect(),
            },
        )
        .unwrap()
    };
    let play = add("Playtest the cart", &["me"], &[], 'H');
    let build = add("Build the receipt", &[], &[&play], 'M');
    let free = add("Fix a typo: it's wrong -- everywhere", &[], &[], 'L');
    assert!(act::is_uuid(&play) && play != build);

    let snap = desk.snapshot(now).unwrap();
    assert_eq!(snap.card(&play).unwrap().lane, Lane::Yours);
    assert_eq!(
        snap.card(&play).unwrap().frees,
        std::slice::from_ref(&build)
    );
    assert_eq!(snap.card(&build).unwrap().lane, Lane::Held);
    let typo = snap.card(&free).unwrap();
    assert_eq!(typo.title, "Fix a typo: it's wrong -- everywhere");
    assert_eq!(typo.reference.as_deref(), Some("cart"));

    // Looking first changes nothing.
    let peek = agent::next(&desk, None, true, now).unwrap();
    assert_eq!(peek.task.as_ref().unwrap().uuid, free);
    assert!(!peek.started);
    assert_eq!(
        desk.snapshot(now).unwrap().card(&free).unwrap().lane,
        Lane::Ready
    );

    // The agent picks the only ready task, and it is held under a claim.
    let next = agent::next(&desk, Some("storefront"), false, now).unwrap();
    let brief = next.task.unwrap();
    assert_eq!(
        (brief.uuid.as_str(), next.started, next.ready),
        (free.as_str(), true, 0)
    );
    assert!(
        brief
            .note
            .as_deref()
            .unwrap()
            .ends_with(&format!("{free}.md"))
    );
    let snap = desk.snapshot(now).unwrap();
    let held = snap.card(&free).unwrap();
    assert_eq!(held.lane, Lane::Doing);
    assert_eq!(held.hold.as_ref().unwrap().state, HoldState::Held);
    assert!(
        agent::next(&desk, None, false, now).unwrap().task.is_none(),
        "nothing else is ready"
    );
    assert!(
        agent::start(&desk, &free[..8], false, now).is_err(),
        "a held task is not taken by accident"
    );

    agent::visit(&desk, &free[..8], "fixed in a1b2c3d;\n  docs next", now).unwrap();
    let closed = agent::done(&desk, &free, Some("done (a1b2c3d)"), now).unwrap();
    assert!(closed.freed.is_empty());
    let snap = desk.snapshot(now).unwrap();
    let finished = snap.card(&free).unwrap();
    assert_eq!(finished.lane, Lane::Done);
    assert_eq!(finished.visits.len(), 2);
    assert_eq!(finished.visits[0].text, "fixed in a1b2c3d; docs next");
    assert!(claim::list().is_empty(), "finishing drops the claim");

    // The person finishes their playtest, which frees the build.
    let closed = agent::done(&desk, &play, None, now).unwrap();
    assert_eq!(closed.freed.len(), 1);
    assert_eq!(closed.freed[0].uuid, build);
    assert_eq!(
        desk.snapshot(now).unwrap().card(&build).unwrap().lane,
        Lane::Ready
    );

    // A start whose session is gone is cleared by the next pick.
    act::start(cfg, &build).unwrap();
    assert_eq!(
        desk.snapshot(now)
            .unwrap()
            .card(&build)
            .unwrap()
            .hold
            .as_ref()
            .unwrap()
            .state,
        HoldState::Unclaimed
    );
    claim::write_in(
        &claim::dir(),
        &Claim {
            uuid: build.clone(),
            pid: Some(i32::MAX),
            born: Some(1),
            who: "claude in storefront (main)".into(),
            session: String::new(),
            cwd: String::new(),
            since: now,
            touched: now,
        },
    )
    .unwrap();
    let next = agent::next(&desk, None, false, now).unwrap();
    assert_eq!(next.cleared.len(), 1);
    assert!(next.cleared[0].why.contains("claude in storefront"));
    assert!(
        next.task.is_none(),
        "the cleared task waits for a look at its repo"
    );
    let snap = desk.snapshot(now).unwrap();
    let cleared = snap.card(&build).unwrap();
    assert_eq!(cleared.lane, Lane::Ready);
    assert!(
        cleared
            .visits
            .last()
            .unwrap()
            .text
            .starts_with("stopped: the session")
    );

    // An agent asks; the person rules; the task goes back to the agents.
    let asked = agent::ask_new(
        &desk,
        NewTask {
            title: "Pick the launch discount".into(),
            project: Some("storefront".into()),
            priority: Some('M'),
            ..Default::default()
        },
        &agent::Ask {
            options: vec!["No discount".into()],
            pick: Some("10% for a week".into()),
            why: Some("It worked last time.".into()),
            context: Some("Launch is Friday.".into()),
            ..Default::default()
        },
    )
    .unwrap();
    let note = act::read_note(desk.notes.as_ref().unwrap(), &asked.uuid).unwrap();
    let choices = waybill_core::note::choices(&note);
    assert_eq!(choices.options, ["10% for a week", "No discount"]);
    assert_eq!(choices.pick.as_deref(), Some("10% for a week"));
    assert_eq!(choices.why.as_deref(), Some("It worked last time."));
    let snap = desk.snapshot(now).unwrap();
    let card = snap.card(&asked.uuid).unwrap();
    assert!(card.decision && card.yours && card.has_note);
    assert_eq!(
        card.pick.as_deref(),
        Some("10% for a week"),
        "the read fills in the pick"
    );
    agent::rule(&desk, &asked.uuid, "10% for a week", now).unwrap();
    let snap = desk.snapshot(now).unwrap();
    let card = snap.card(&asked.uuid).unwrap();
    assert!(!card.decision && !card.yours);
    assert_eq!(card.lane, Lane::Ready);
    assert_eq!(
        card.visits[0].text, "Me: 10% for a week (the pick)",
        "the ruling says it took the pick, for the take rate"
    );
    assert!(
        snap.log
            .iter()
            .any(|e| e.uuid == asked.uuid && e.kind == Kind::Ruling)
    );
    assert!(
        act::read_note(desk.notes.as_ref().unwrap(), &asked.uuid)
            .unwrap()
            .contains("## Decided 2")
    );

    // Changes by hand: priority, a tag, a wait.
    act::modify(
        cfg,
        &build,
        &[
            Change::Priority('H'),
            Change::AddTag("me".into()),
            Change::Wait("someday".into()),
        ],
    )
    .unwrap();
    let snap = desk.snapshot(now).unwrap();
    let card = snap.card(&build).unwrap();
    assert_eq!(
        (card.priority, card.yours, card.lane),
        ('H', true, Lane::Parked)
    );
    act::modify(
        cfg,
        &build,
        &[Change::Wait(String::new()), Change::DropTag("me".into())],
    )
    .unwrap();
    assert_eq!(
        desk.snapshot(now).unwrap().card(&build).unwrap().lane,
        Lane::Ready
    );

    // An edit holds each change to the house rules and logs what it did.
    let refused = agent::edit(
        &desk,
        &build[..8],
        &[Change::AddTag("urgent".into())],
        false,
        now,
    );
    assert!(refused.unwrap_err().to_string().contains("+urgent"));
    let edited = agent::edit(
        &desk,
        &build[..8],
        &[
            Change::Title("Build the receipt: +bug project:x status:deleted".into()),
            Change::Ref(String::new()),
            Change::AddTag("bug".into()),
        ],
        false,
        now,
    )
    .unwrap();
    assert_eq!(
        edited.changes,
        [
            "title \"Build the receipt: +bug project:x status:deleted\"",
            "ref cleared",
            "+bug",
        ]
    );
    let snap = desk.snapshot(now).unwrap();
    let card = snap.card(&build).unwrap();
    assert_eq!(
        card.title,
        "Build the receipt: +bug project:x status:deleted"
    );
    assert_eq!(
        (card.project.as_str(), card.lane),
        ("storefront", Lane::Ready)
    );
    assert_eq!(card.reference, None);
    assert_eq!(card.tags, ["bug"]);
    assert!(
        card.visits
            .last()
            .unwrap()
            .text
            .starts_with("edited: title")
    );

    // A note: looking writes nothing, set heads it with the title, append adds.
    use waybill_core::agent::NoteEdit;
    let looked = agent::note(&desk, &build[..8], NoteEdit::Look, now).unwrap();
    assert!(!looked.exists && looked.changed.is_none());
    assert!(looked.path.ends_with(&format!("{build}.md")));
    assert!(agent::note(&desk, &build[..8], NoteEdit::Append("  "), now).is_err());
    agent::note(&desk, &build[..8], NoteEdit::Append("Context first."), now).unwrap();
    let set = agent::note(&desk, &build, NoteEdit::Set("Print the receipt."), now).unwrap();
    assert_eq!(set.changed, Some("set"));
    let appended = agent::note(
        &desk,
        &build[..8],
        NoteEdit::Append("## Found\n\nThe printer."),
        now,
    )
    .unwrap();
    assert_eq!(
        appended.text.as_deref(),
        Some(
            "# Build the receipt: +bug project:x status:deleted\n\nPrint the receipt.\n\n## Found\n\nThe printer.\n"
        )
    );
    assert!(desk.snapshot(now).unwrap().card(&build).unwrap().has_note);

    // A drop needs its fields in the taskrc, or Taskwarrior would write
    // `resolution:wont` over the title. Without them it refuses, untouched.
    let ship = add("Ship the receipt", &[], &[&build], 'M');
    let refused = agent::drop(
        &desk,
        &build[..8],
        Outcome::Wont,
        None,
        Some("not now"),
        now,
    );
    assert!(
        refused
            .unwrap_err()
            .to_string()
            .contains("uda.resolution.type")
    );
    let snap = desk.snapshot(now).unwrap();
    let card = snap.card(&build).unwrap();
    assert!(card.outcome.is_none() && card.title.starts_with("Build the receipt"));
    assert!(
        card.visits.iter().all(|v| v.text != "not now"),
        "nothing half done"
    );
    let rc = dir.join("taskrc");
    let mut text = std::fs::read_to_string(&rc).unwrap();
    text.push_str("uda.resolution.type=string\nuda.dupof.type=string\n");
    std::fs::write(&rc, text).unwrap();

    // Dropping an open task frees what waits on it and tells it why.
    let dropped = agent::drop(
        &desk,
        &build[..8],
        Outcome::Wont,
        None,
        Some("not now"),
        now,
    )
    .unwrap();
    assert_eq!((dropped.was, dropped.freed.len()), (None, 1));
    assert_eq!(dropped.freed[0].uuid, ship);
    let snap = desk.snapshot(now).unwrap();
    let card = snap.card(&build).unwrap();
    assert_eq!((card.lane, card.outcome), (Lane::Done, Some(Outcome::Wont)));
    assert_eq!(card.visits.last().unwrap().text, "not now");
    assert_eq!(snap.pulse.lanes.dropped, 1);
    let ship_card = snap.card(&ship).unwrap();
    assert_eq!(ship_card.lane, Lane::Ready);
    assert!(ship_card.visits[0].text.contains("dropped as won't do"));
    assert!(
        snap.log.iter().any(|e| e.uuid == build
            && e.kind == Kind::Dropped
            && e.outcome == Some(Outcome::Wont))
    );

    // A task closed as done can turn out to be a drop: it keeps its close
    // time. A duplicate names the card that covers it.
    let before = desk.snapshot(now).unwrap().card(&free).unwrap().ended;
    let d = agent::drop(
        &desk,
        &free[..8],
        Outcome::Duplicate,
        Some(&ship[..8]),
        None,
        now,
    )
    .unwrap();
    assert_eq!(d.was, Some(Outcome::Done));
    assert_eq!(
        d.dup_of.as_ref().map(|n| n.uuid.as_str()),
        Some(ship.as_str())
    );
    let snap = desk.snapshot(now).unwrap();
    let card = snap.card(&free).unwrap();
    assert_eq!(card.outcome, Some(Outcome::Duplicate));
    assert_eq!(card.dup_of.as_deref(), Some(ship.as_str()));
    assert_eq!(card.ended, before, "reclassifying keeps the day it closed");
    // A drop can change reason, but not to the one it has.
    assert!(agent::drop(&desk, &build, Outcome::Wont, None, None, now).is_err());
    agent::drop(&desk, &build, Outcome::Invalid, None, None, now).unwrap();
    assert_eq!(
        desk.snapshot(now).unwrap().card(&build).unwrap().outcome,
        Some(Outcome::Invalid)
    );
    assert!(
        agent::done(&desk, &build, None, now).is_err(),
        "a drop is closed"
    );

    // An agent settles two forks itself and keeps working; the person
    // overturns one, which files the rework, and keeps the other.
    let wire = add("Wire the cart", &[], &[], 'M');
    let fork = |question: &str, pick: &str, other: &str| {
        agent::heads_up(
            &desk,
            &wire[..8],
            question,
            &agent::Ask {
                options: vec![other.into()],
                pick: Some(pick.into()),
                why: Some("it is what the ledger does".into()),
                ..Default::default()
            },
            now,
        )
        .unwrap()
    };
    fork(
        "Pick the rounding rule",
        "Round half to even",
        "Odd cent to the largest line",
    );
    fork("Name the total column", "total", "sum");
    let snap = desk.snapshot(now).unwrap();
    let card = snap.card(&wire).unwrap();
    assert_eq!(card.lane, Lane::Ready, "a heads-up blocks nothing");
    assert!(card.flagged && card.tags.is_empty());
    assert_eq!(card.heads_ups.len(), 2);
    assert_eq!(card.heads_ups[0].pick, "Round half to even");
    assert!(
        agent::heads_up(&desk, &wire, "Q", &agent::Ask::default(), now).is_err(),
        "a heads-up needs a pick"
    );

    let o = agent::overturn(&desk, &wire[..8], "odd cent to the largest line", now).unwrap();
    assert_eq!(o.now, "Odd cent to the largest line");
    let snap = desk.snapshot(now).unwrap();
    let rework = snap.card(&o.follow_up.uuid).unwrap();
    assert_eq!(
        (rework.lane, rework.waits_on.as_slice()),
        (Lane::Held, std::slice::from_ref(&wire)),
        "the rework waits for the task it changes"
    );
    let card = snap.card(&wire).unwrap();
    assert_eq!(card.heads_ups.len(), 1, "one still waits");
    assert!(card.flagged);
    assert!(
        card.visits
            .iter()
            .any(|v| v.text.ends_with("(not the pick: Round half to even)"))
    );
    agent::keep(&desk, &wire[..8], now).unwrap();
    let snap = desk.snapshot(now).unwrap();
    let card = snap.card(&wire).unwrap();
    assert!(
        card.heads_ups.is_empty() && !card.flagged,
        "nothing waits, so no tag"
    );
    assert!(
        agent::keep(&desk, &wire, now).is_err(),
        "nothing left to keep"
    );
    let p = snap
        .pulse
        .projects
        .iter()
        .find(|p| p.name == "storefront")
        .unwrap();
    assert_eq!((p.picks_taken, p.picks_passed), (2, 1));

    // One nobody looks at settles after three days, at the next pick.
    fork("Pick the cart icon", "a basket", "a bag");
    let later = now + (waybill_core::model::SETTLE_DAYS + 1) * clock::DAY;
    assert!(
        desk.snapshot(later)
            .unwrap()
            .card(&wire)
            .unwrap()
            .heads_ups
            .is_empty(),
        "an old heads-up no longer waits"
    );
    let n = agent::next(&desk, Some("nothing-here"), false, later).unwrap();
    assert_eq!(n.settled.len(), 1);
    let snap = desk.snapshot(later).unwrap();
    assert!(!snap.card(&wire).unwrap().flagged);
    let md = act::read_note(desk.notes.as_ref().unwrap(), &wire).unwrap();
    assert!(md.contains("Settled "), "{md}");

    let _ = std::fs::remove_dir_all(&dir);
}
