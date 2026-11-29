//! Board: every open task in the lane it stands in, plus what closed today.
//! Dragging a card to another lane does what the lane means.

use super::{Tx, open};
use crate::charts::{self, Canvas};
use crate::shell::Msg;
use crate::theme::{self, Rgba};
use crate::ui::{self, chip, hbox, label, vbox};
use gtk::prelude::*;
use gtk::{gdk, glib};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use waybill_core::agent::go_line;
use waybill_core::claim::HoldState;
use waybill_core::model::{Card, Lane, Outcome, ProjectGlance, Snapshot, Verdict};
use waybill_core::plan::{self, Roster};
use waybill_core::say::{Action, dropped};

/// A bar split into colored parts.
type Split = Canvas<Vec<(f64, Rgba)>>;

struct Column {
    lane: Lane,
    count: gtk::Label,
    mix: Split,
    list: gtk::Box,
}

/// Where each card stands and whether it is the user's, for a drop to read.
type Standing = Rc<RefCell<HashMap<String, (Lane, bool)>>>;

pub struct BoardView {
    pub root: gtk::Box,
    columns: Vec<Column>,
    standing: Standing,
    tx: Tx,
    /// The roster band over the lanes, which `p` folds away.
    tally: gtk::Label,
    tiles: gtk::FlowBox,
    rest: gtk::Label,
    bars: RefCell<Vec<Split>>,
    fold: gtk::Button,
    /// The project the first Send tile is for, for `g`.
    first_send: RefCell<Option<(String, bool)>>,
}

const COLUMNS: [(Lane, &str, &str, &str); 5] = [
    (
        Lane::Ready,
        "Ready for agents",
        "accent",
        "Nothing is waiting for an agent.",
    ),
    (Lane::Doing, "Doing", "ok", "Nothing is started."),
    (
        Lane::Yours,
        "Needs you",
        "warn",
        "Nothing needs your hands.",
    ),
    (
        Lane::Held,
        "Held",
        "plain",
        "Nothing waits on another task.",
    ),
    (
        Lane::Done,
        "Done today",
        "done",
        "Nothing has closed yet today.",
    ),
];

impl BoardView {
    pub fn new(tx: Tx) -> BoardView {
        let outer = vbox(12);
        let root = hbox(12);
        root.add_css_class("board");
        root.set_homogeneous(true);
        root.set_vexpand(true);
        let standing: Standing = Rc::new(RefCell::new(HashMap::new()));
        let columns = COLUMNS
            .iter()
            .map(|(lane, title, class, _)| {
                let col = vbox(8);
                col.add_css_class("lane");
                let head = hbox(8);
                head.add_css_class("lane-head");
                head.append(&label("●", &["lamp", class]));
                head.append(&label(title, &["lane-title"]));
                head.append(&ui::spring());
                let count = label("0", &["lane-count", "num"]);
                head.append(&count);
                let mix = Canvas::new(0, 4, Vec::new(), |f, parts: &Vec<(f64, Rgba)>| {
                    charts::split(f, parts)
                });
                mix.area.set_tooltip_text(Some(if *lane == Lane::Done {
                    "The day's closes by how they ended: done, won't do, invalid, duplicate"
                } else {
                    "The lane by priority: high, medium, low"
                }));
                let list = vbox(8);
                list.add_css_class("lane-list");
                col.append(&head);
                col.append(&mix.area);
                col.append(&ui::scrolled(&list));

                let drop = gtk::DropTarget::new(glib::Type::STRING, gdk::DragAction::MOVE);
                let (tx, standing, to) = (tx.clone(), standing.clone(), *lane);
                drop.connect_drop(move |_, value, _, _| {
                    let Ok(uuid) = value.get::<String>() else {
                        return false;
                    };
                    let Some((from, yours)) = standing.borrow().get(&uuid).copied() else {
                        return false;
                    };
                    let msg = match dropped(&uuid, from, yours, to) {
                        Ok(Some(action)) => Msg::Do(action),
                        Ok(None) => return false,
                        Err(why) => Msg::Did(Err(why.to_string())),
                    };
                    let _ = tx.send_blocking(msg);
                    true
                });
                col.add_controller(drop);
                root.append(&col);
                Column {
                    lane: *lane,
                    count,
                    mix,
                    list,
                }
            })
            .collect();
        let roster = vbox(8);
        roster.add_css_class("roster");
        let head = hbox(10);
        head.add_css_class("lane-head");
        head.append(&label("Projects", &["lane-title"]));
        let tally = label("", &["dim", "small"]);
        tally.set_ellipsize(gtk::pango::EllipsizeMode::End);
        head.append(&tally);
        head.append(&ui::spring());
        let folded = Rc::new(std::cell::Cell::new(false));
        let fold = gtk::Button::new();
        fold.add_css_class("ghost");
        fold.set_child(Some(&keyed_small("Fold", "p")));
        head.append(&fold);
        roster.append(&head);
        let tiles = gtk::FlowBox::new();
        tiles.add_css_class("roster-tiles");
        tiles.set_selection_mode(gtk::SelectionMode::None);
        tiles.set_homogeneous(true);
        tiles.set_min_children_per_line(1);
        tiles.set_max_children_per_line(6);
        tiles.set_column_spacing(8);
        tiles.set_row_spacing(8);
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(236)
            .child(&tiles)
            .build();
        let rest = label("", &["dim", "small"]);
        rest.set_xalign(0.0);
        rest.set_wrap(true);
        let inner = vbox(8);
        inner.append(&scroll);
        inner.append(&rest);
        let body = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::SlideDown)
            .reveal_child(true)
            .child(&inner)
            .build();
        roster.append(&body);
        {
            let (body, folded, fold) = (body.clone(), folded.clone(), fold.clone());
            fold.clone().connect_clicked(move |_| {
                let now = !folded.get();
                folded.set(now);
                body.set_reveal_child(!now);
                fold.set_child(Some(&keyed_small(if now { "Unfold" } else { "Fold" }, "p")));
            });
        }
        outer.append(&roster);
        outer.append(&root);
        BoardView {
            root: outer,
            columns,
            standing,
            tx,
            tally,
            tiles,
            rest,
            bars: RefCell::new(Vec::new()),
            fold,
            first_send: RefCell::new(None),
        }
    }

    /// Folds the roster away, or brings it back (`p`).
    pub fn fold(&self) {
        self.fold.emit_clicked();
    }

    /// Copies the go line for the first project there is to send (`g`).
    pub fn send_first(&self) -> bool {
        let Some((p, trusted)) = self.first_send.borrow().clone() else {
            return false;
        };
        send(&self.root, &self.tx, &p, trusted);
        true
    }

    fn set_roster(&self, s: &Snapshot) {
        let r = plan::roster(s);
        self.tally.set_label(&r.tally());
        self.tiles.remove_all();
        let mut bars = Vec::new();
        let first = r.rows.iter().position(|g| g.verdict == Verdict::Send);
        for (i, g) in r.rows.iter().enumerate() {
            let (tile, bar) = tile(s, &r, g, first == Some(i), &self.root, &self.tx);
            self.tiles.append(&tile);
            bars.push(bar);
        }
        *self.bars.borrow_mut() = bars;
        *self.first_send.borrow_mut() = r
            .rows
            .iter()
            .find(|g| g.verdict == Verdict::Send)
            .map(|g| (g.project.clone(), g.trusted));
        self.rest.set_label(&quiet_line(&r));
        self.rest.set_visible(!r.waiting.is_empty());
        self.tiles.set_visible(!r.rows.is_empty());
    }

    pub fn set(&self, s: &Snapshot) {
        self.set_roster(s);
        let pal = theme::current();
        *self.standing.borrow_mut() = s
            .cards
            .iter()
            .filter(|c| c.ended.is_none())
            .map(|c| (c.uuid.clone(), (c.lane, c.yours)))
            .collect();
        for (col, (_, _, _, empty)) in self.columns.iter().zip(COLUMNS) {
            let cards = s.lane(col.lane);
            col.count.set_label(&cards.len().to_string());
            if col.lane == Lane::Done {
                // The day's closes by how they ended.
                col.mix.set(
                    Outcome::ALL
                        .iter()
                        .map(|&o| {
                            let n = cards.iter().filter(|c| c.outcome == Some(o)).count();
                            (n as f64, pal.outcome(o))
                        })
                        .collect(),
                );
            } else {
                let of = |p: char| cards.iter().filter(|c| c.priority == p).count() as f64;
                let rest = cards.len() as f64 - of('H') - of('M') - of('L');
                col.mix.set(vec![
                    (of('H'), pal.bad),
                    (of('M'), pal.fg.with_alpha(0.55)),
                    (of('L') + rest, pal.dim.with_alpha(0.45)),
                ]);
            }
            ui::clear(&col.list);
            if cards.is_empty() {
                col.list.append(&ui::wrapped(empty, &["empty"], 3));
            }
            for c in cards {
                col.list.append(&card(s, c, &self.tx));
            }
            if col.lane == Lane::Held {
                let parked = s.lane(Lane::Parked);
                if !parked.is_empty() {
                    let head = hbox(8);
                    head.add_css_class("sub-head");
                    head.append(&label("Parked until later", &["dim"]));
                    head.append(&ui::spring());
                    head.append(&label(&parked.len().to_string(), &["dim", "num"]));
                    col.list.append(&head);
                    for c in parked {
                        let b = card(s, c, &self.tx);
                        b.add_css_class("parked");
                        col.list.append(&b);
                    }
                }
            }
        }
    }

    pub fn play(&self) {
        for c in &self.columns {
            c.mix.play();
        }
        for b in self.bars.borrow().iter() {
            b.play();
        }
    }
}

fn keyed_small(text: &str, key: &str) -> gtk::Box {
    let inner = hbox(6);
    inner.append(&label(text, &[]));
    inner.append(&label(key, &["key"]));
    inner
}

/// Copies a project's go line and says so in the footer.
fn send(w: &impl IsA<gtk::Widget>, tx: &Tx, project: &str, trusted: bool) {
    w.as_ref().clipboard().set_text(&go_line(project, trusted));
    let _ = tx.send_blocking(Msg::Said(format!(
        "Copied the go line for {project}: paste it into a new session"
    )));
}

/// The chip color for a verdict.
pub fn verdict_class(v: Verdict) -> &'static str {
    match v {
        Verdict::Send => "ok",
        Verdict::Picks | Verdict::Call => "violet",
        Verdict::Hands => "warn",
        Verdict::Running => "accent",
        Verdict::Waiting => "plain",
    }
}

/// A project's open cards by lane, drawn to the roster's one scale.
fn lane_parts(r: &Roster, g: &ProjectGlance) -> Vec<(f64, Rgba)> {
    let pal = theme::current();
    let n = |v: usize| v as f64;
    vec![
        (n(g.doing), pal.ok),
        (n(g.ready), pal.accent),
        (n(g.decisions), pal.violet),
        (n(g.hands), pal.warn),
        (n(g.held), pal.fg.with_alpha(0.3)),
        (n(g.parked), pal.dim.with_alpha(0.3)),
        (n(r.most.saturating_sub(g.open())), pal.fg.with_alpha(0.0)),
    ]
}

/// The projects with nothing to do about them yet, named in one line.
fn quiet_line(r: &Roster) -> String {
    let names: Vec<&str> = r.waiting.iter().map(|g| g.project.as_str()).collect();
    format!("Waiting on a date or other work: {}", names.join(", "))
}

/// One project on the roster: its verdict, its lanes on the shared scale,
/// the card the verdict is about, and Send when an agent can go.
fn tile(
    s: &Snapshot,
    r: &Roster,
    g: &ProjectGlance,
    first: bool,
    root: &gtk::Box,
    tx: &Tx,
) -> (gtk::Box, Split) {
    let t = vbox(6);
    t.add_css_class("glance");
    t.add_css_class(g.verdict.id());
    let head = hbox(8);
    head.append(&chip(g.verdict.name(), verdict_class(g.verdict)));
    let name = ui::project(&g.project);
    name.add_css_class("glance-name");
    name.set_max_width_chars(16);
    head.append(&name);
    head.append(&ui::spring());
    if g.verdict == Verdict::Picks {
        let b = gtk::Button::new();
        b.add_css_class("ghost");
        b.add_css_class("take");
        b.set_label(if g.picks.len() == 1 {
            "Take it"
        } else {
            "Take all"
        });
        let tip: Vec<String> = g
            .picks
            .iter()
            .map(|p| {
                let title = s.card(&p.uuid).map(|c| c.title.as_str()).unwrap_or("");
                format!("{title}: {}", p.option)
            })
            .collect();
        b.set_tooltip_text(Some(&tip.join("\n")));
        let (tx, picks) = (tx.clone(), g.picks.clone());
        b.connect_clicked(move |_| {
            for p in &picks {
                let _ = tx.send_blocking(Msg::Do(Action::Rule(p.uuid.clone(), p.option.clone())));
            }
        });
        head.append(&b);
    }
    if g.verdict == Verdict::Send {
        let b = gtk::Button::new();
        b.add_css_class("ghost");
        b.add_css_class("send");
        if first {
            b.set_child(Some(&keyed_small("Send", "g")));
        } else {
            b.set_label("Send");
        }
        b.set_tooltip_text(Some("Copy the line that sets a new session to work here"));
        let (tx, root, p, trusted) = (tx.clone(), root.clone(), g.project.clone(), g.trusted);
        b.connect_clicked(move |_| send(&root, &tx, &p, trusted));
        head.append(&b);
    }
    t.append(&head);
    let bar = Canvas::new(0, 6, lane_parts(r, g), |f, parts: &Vec<(f64, Rgba)>| {
        charts::split(f, parts)
    });
    t.append(&bar.area);
    let counts = label(&plan::counts(g), &["small", "num"]);
    counts.set_ellipsize(gtk::pango::EllipsizeMode::End);
    counts.set_max_width_chars(26);
    counts.set_tooltip_text(Some(&plan::counts(g)));
    t.append(&counts);
    if let Some(c) = g.lead.as_deref().and_then(|u| s.card(u)) {
        let text = match &c.pick {
            Some(p) if g.verdict == Verdict::Picks => format!("{}: {p}", c.title),
            _ => c.title.clone(),
        };
        let l = label(&text, &["small", "dim"]);
        l.set_xalign(0.0);
        l.set_ellipsize(gtk::pango::EllipsizeMode::End);
        l.set_max_width_chars(26);
        let b = ui::row_button(&l, &["lead"]);
        let (tx, uuid) = (tx.clone(), c.uuid.clone());
        b.connect_clicked(move |_| open(&tx, &uuid));
        t.append(&b);
    }
    t.set_valign(gtk::Align::Start);
    (t, bar)
}

/// One task as a card. The whole card is a button that opens it, and it can
/// be dragged to another lane.
pub fn card(s: &Snapshot, c: &Card, tx: &Tx) -> gtk::Button {
    let body = vbox(7);
    let gone = c.outcome.filter(|o| o.dropped());
    body.append(&match gone {
        Some(o) => ui::struck(&c.title, o, &["card-title", "struck"], 3),
        None => ui::wrapped(&c.title, &["card-title"], 3),
    });

    let meta = hbox(6);
    meta.append(&ui::project(&c.project));
    if let Some(p) = ui::priority(c.priority) {
        meta.append(&p);
    }
    if c.alarm {
        meta.append(&chip("alarm", "bad"));
    }
    if c.decision {
        meta.append(&chip("decision", "violet"));
    }
    for t in c.tags.iter().take(2) {
        meta.append(&chip(t, ui::tag_class(t)));
    }
    meta.append(&ui::spring());
    match c.lane {
        Lane::Doing => {
            if c.yours {
                meta.append(&chip("you", "warn"));
            }
        }
        Lane::Done | Lane::Past => {
            if let Some(o) = gone {
                meta.append(&ui::outcome(o));
            }
            if let Some(end) = c.ended {
                meta.append(&label(&ui::when(s, end), &["num", "dim"]));
            }
        }
        _ => {
            if !c.frees.is_empty() {
                let (word, class) = if c.yours {
                    ("frees", "warn")
                } else {
                    ("opens", "accent")
                };
                meta.append(&chip(&format!("{word} {}", c.frees.len()), class));
            } else if c.blocked {
                meta.append(&chip(&format!("waits on {}", c.waits_on.len()), "plain"));
            }
        }
    }
    body.append(&meta);
    // A drop carries its reason in its own words.
    if gone.is_some()
        && let Some(why) = c.visits.last()
    {
        body.append(&ui::wrapped(&why.text, &["why", "small"], 2));
    }

    let doing = c.lane == Lane::Doing;
    if doing {
        // Who has it, or that nobody does.
        let hold = hbox(6);
        let state = c.hold.as_ref().map(|h| h.state);
        let stale = state == Some(HoldState::Stale);
        hold.append(&label(
            "●",
            &[
                "lamp",
                if stale { "bad" } else { "ok" },
                if stale { "still" } else { "live" },
            ],
        ));
        let who = match (&c.hold, state) {
            (Some(h), Some(HoldState::Held)) => h.who.clone(),
            (Some(h), Some(HoldState::Stale)) if !h.who.is_empty() => format!("left by {}", h.who),
            (_, Some(HoldState::Stale)) => "left from before the last boot".to_string(),
            _ => "no claim".to_string(),
        };
        let l = label(
            &format!(
                "{} · {who}",
                match ui::age(s, c).as_str() {
                    "now" => "just started".to_string(),
                    age => format!("held {age}"),
                }
            ),
            &["num", "small", if stale { "bad" } else { "ok" }],
        );
        l.set_ellipsize(gtk::pango::EllipsizeMode::End);
        hold.append(&l);
        body.append(&hold);
    }
    if !c.visits.is_empty() && !matches!(c.lane, Lane::Done | Lane::Past) {
        let foot = hbox(6);
        let n = c.visits.len();
        let last = c.visits.iter().map(|v| v.at).max().unwrap_or(c.entry);
        let ago = ui::ago(s.now - last);
        foot.append(&label(
            &format!(
                "{n} {} · last {ago}",
                if n == 1 { "visit" } else { "visits" }
            ),
            &["dim", "small"],
        ));
        foot.append(&ui::spring());
        if c.activity.iter().any(|v| *v > 0) {
            let bars = Canvas::new(48, 12, c.activity.clone(), |f, d: &Vec<u16>| {
                charts::activity(f, d)
            });
            bars.area.set_valign(gtk::Align::Center);
            foot.append(&bars.area);
        }
        body.append(&foot);
    }

    let b = ui::row_button(&body, &["card"]);
    if c.yours {
        b.add_css_class("yours");
    }
    if c.alarm {
        b.add_css_class("alarm");
    }
    if doing {
        b.add_css_class("doing");
    }
    if let Some(o) = gone {
        b.add_css_class("dropped");
        b.add_css_class(o.id());
    }
    let (tx, uuid) = (tx.clone(), c.uuid.clone());
    b.connect_clicked(move |_| open(&tx, &uuid));
    if c.ended.is_none() {
        let drag = gtk::DragSource::new();
        drag.set_actions(gdk::DragAction::MOVE);
        drag.set_content(Some(&gdk::ContentProvider::for_value(&c.uuid.to_value())));
        b.add_controller(drag);
    }
    b
}
