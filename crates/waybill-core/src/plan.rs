//! Where each view puts things: the lanes in board order, the Desk's
//! sections, what the drawer has room for and the headline over both. They
//! are worked out here, once, so the board, the drawer and the phone show
//! the same cards in the same order.

use crate::model::{Card, Lane, ProjectGlance, Snapshot, Verdict};
use serde::{Serialize, Serializer};

/// The board's lanes, left to right: the lane, its title and what it says
/// when it is empty. Parked cards sit under Held.
pub const LANES: [(Lane, &str, &str); 6] = [
    (
        Lane::Ready,
        "Ready for agents",
        "Nothing is waiting for an agent.",
    ),
    (Lane::Doing, "Doing", "Nothing is started."),
    (Lane::Yours, "Needs you", "Nothing needs your hands."),
    (Lane::Held, "Held", "Nothing waits on another task."),
    (Lane::Parked, "Parked until later", "Nothing is parked."),
    (Lane::Done, "Done today", "Nothing has closed yet today."),
];

/// How many rows the drawer shows below its decisions.
pub const DRAWER_ROWS: usize = 6;

fn uuids<S: Serializer>(cards: &[&Card], s: S) -> Result<S::Ok, S::Error> {
    s.collect_seq(cards.iter().map(|c| c.uuid.as_str()))
}

/// The sentence over the Desk and the drawer.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Headline {
    /// "12 tasks wait on you."
    pub count: String,
    /// "4 of them hold up 8 others.", when any do.
    pub holding: Option<String>,
    /// "Something broke.", while an alarm is open.
    pub broke: Option<String>,
}

pub fn headline(s: &Snapshot) -> Headline {
    let p = &s.pulse;
    let count = match s.lane(Lane::Yours).len() {
        0 => "Nothing is waiting on you.".to_string(),
        1 => "One task waits on you.".to_string(),
        n => format!("{n} tasks wait on you."),
    };
    let holding = (p.holding > 0).then(|| {
        format!(
            "{} of them hold{} up {} other{}.",
            p.holding,
            if p.holding == 1 { "s" } else { "" },
            p.held_up,
            if p.held_up == 1 { "" } else { "s" },
        )
    });
    let broke = match crate::lamp::alarms(s).len() {
        0 => None,
        1 => Some("Something broke.".to_string()),
        n => Some(format!("{n} things broke.")),
    };
    Headline {
        count,
        holding,
        broke,
    }
}

/// The Desk's three sections, each in the order it is shown.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Desk<'a> {
    /// Tasks of yours that free others, the most first.
    #[serde(serialize_with = "uuids")]
    pub frees: Vec<&'a Card>,
    /// Decisions that free nothing (one that does is under `frees`).
    #[serde(serialize_with = "uuids")]
    pub decisions: Vec<&'a Card>,
    /// The rest of your hands, grouped by project, the busiest first.
    #[serde(serialize_with = "uuids")]
    pub hands: Vec<&'a Card>,
    /// Cards whose agents went ahead on a fork, waiting to be looked over,
    /// the oldest first.
    #[serde(serialize_with = "uuids")]
    pub heads_ups: Vec<&'a Card>,
    /// The most any one card frees, for the bars (at least 1).
    pub most: usize,
}

pub fn desk(s: &Snapshot) -> Desk<'_> {
    let yours = s.lane(Lane::Yours);
    let most = yours
        .iter()
        .map(|c| c.frees.len())
        .max()
        .unwrap_or(0)
        .max(1);
    let frees = yours
        .iter()
        .filter(|c| !c.frees.is_empty())
        .copied()
        .collect();
    let decisions = yours
        .iter()
        .filter(|c| c.decision && c.frees.is_empty())
        .copied()
        .collect();
    let rest: Vec<&Card> = yours
        .iter()
        .filter(|c| !c.decision && c.frees.is_empty())
        .copied()
        .collect();
    let mut projects: Vec<&str> = rest.iter().map(|c| c.project.as_str()).collect();
    projects.sort();
    projects.dedup();
    projects.sort_by_key(|p| std::cmp::Reverse(rest.iter().filter(|c| c.project == *p).count()));
    let hands = projects
        .iter()
        .flat_map(|p| rest.iter().filter(move |c| c.project == *p).copied())
        .collect();
    let mut heads_ups: Vec<&Card> = s.cards.iter().filter(|c| !c.heads_ups.is_empty()).collect();
    heads_ups.sort_by(|a, b| {
        let first = |c: &Card| c.heads_ups.iter().map(|h| h.date.clone()).min();
        first(a).cmp(&first(b)).then(a.title.cmp(&b.title))
    });
    Desk {
        frees,
        decisions,
        hands,
        heads_ups,
        most,
    }
}

/// What the drawer (and the phone's widget) has room for.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Drawer<'a> {
    /// Open alarms, at most three: something broke.
    #[serde(serialize_with = "uuids")]
    pub alarms: Vec<&'a Card>,
    /// Decisions, at most three: a click settles them.
    #[serde(serialize_with = "uuids")]
    pub decisions: Vec<&'a Card>,
    /// The rest of your tasks, by what they free, to fill the rows.
    #[serde(serialize_with = "uuids")]
    pub rest: Vec<&'a Card>,
    /// How many of yours did not fit.
    pub more: usize,
}

pub fn drawer(s: &Snapshot) -> Drawer<'_> {
    let yours = s.lane(Lane::Yours);
    let alarms: Vec<&Card> = crate::lamp::alarms(s).into_iter().take(3).collect();
    let (decisions, rest): (Vec<&Card>, Vec<&Card>) =
        yours.iter().filter(|c| !c.alarm).partition(|c| c.decision);
    let decisions: Vec<&Card> = decisions.into_iter().take(3).collect();
    let shown = DRAWER_ROWS.saturating_sub(decisions.len());
    let rest: Vec<&Card> = rest.into_iter().take(shown).collect();
    let more = yours.len().saturating_sub(decisions.len() + rest.len());
    Drawer {
        alarms,
        decisions,
        rest,
        more,
    }
}

/// The roster: every project with an open card, by what it needs. Each gets
/// a row except the waiting ones, which are only named: nothing can be done
/// about them yet.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Roster {
    /// Send first, by what the ready work frees; then the user's calls and
    /// hands, by what they hold; then the running ones.
    pub rows: Vec<ProjectGlance>,
    pub waiting: Vec<ProjectGlance>,
    /// The most open cards any one project has, so every bar is drawn to
    /// one scale (at least 1).
    pub most: usize,
}

impl Roster {
    /// How many projects have this verdict.
    pub fn count(&self, v: Verdict) -> usize {
        self.rows
            .iter()
            .chain(&self.waiting)
            .filter(|g| g.verdict == v)
            .count()
    }

    /// The overview's two sentences: where agents can go, then what waits
    /// on the user.
    pub fn headline(&self) -> (String, Option<String>) {
        let n = |v| self.count(v);
        let lead = match n(Verdict::Send) {
            0 => "No project has work an agent can take.".to_string(),
            1 => "One project has work an agent can take.".to_string(),
            k => format!("{k} projects have work an agent can take."),
        };
        let mut rest = Vec::new();
        let mut say = |k: usize, one: &str, many: &str| {
            if k > 0 {
                rest.push(if k == 1 {
                    one.to_string()
                } else {
                    format!("{k} {many}")
                });
            }
        };
        say(
            n(Verdict::Picks),
            "one has picks to take",
            "have picks to take",
        );
        say(n(Verdict::Call), "one needs your call", "need your call");
        say(n(Verdict::Hands), "one needs your hands", "need your hands");
        say(n(Verdict::Running), "one is running", "are running");
        let rest = (!rest.is_empty()).then(|| {
            let mut text = rest.join(", ");
            if let Some(first) = text.get(..1) {
                text = first.to_uppercase() + &text[1..];
            }
            text + "."
        });
        (lead, rest)
    }

    /// "2 to send · 1 call · 1 running", leaving out what has none.
    pub fn tally(&self) -> String {
        let words = [
            (Verdict::Send, "to send"),
            (Verdict::Picks, "with picks"),
            (Verdict::Call, "your call"),
            (Verdict::Hands, "your hands"),
            (Verdict::Running, "running"),
        ];
        let parts: Vec<String> = words
            .iter()
            .map(|&(v, w)| (self.count(v), w))
            .filter(|(n, _)| *n > 0)
            .map(|(n, w)| format!("{n} {w}"))
            .collect();
        if parts.is_empty() {
            "Nothing to send.".to_string()
        } else {
            parts.join(" · ")
        }
    }
}

/// What a project's row says under its bar: the verdict's own count and
/// what it frees, then whatever else waits on the user there.
pub fn counts(g: &ProjectGlance) -> String {
    let plural =
        |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    let mut parts = vec![match g.verdict {
        Verdict::Send => format!("{} ready", g.ready),
        Verdict::Picks => plural(g.picks.len(), "pick", "picks"),
        Verdict::Call => plural(g.decisions, "decision", "decisions"),
        Verdict::Hands => format!("{} of yours", g.hands),
        Verdict::Running => g.who.clone().unwrap_or_else(|| "no claim".to_string()),
        Verdict::Waiting => format!("{} held, {} parked", g.held, g.parked),
    }];
    if g.verdict == Verdict::Picks && g.running {
        parts.push("running".to_string());
    }
    if g.verdict == Verdict::Running && g.ready > 0 {
        parts.push(format!("{} ready behind it", g.ready));
    }
    if g.frees > 0 {
        parts.push(match g.verdict {
            Verdict::Send => format!("frees {}", g.frees),
            _ => format!("holds {}", g.frees),
        });
    }
    if !matches!(g.verdict, Verdict::Call | Verdict::Picks) && g.decisions > 0 {
        parts.push(format!("+{}", plural(g.decisions, "decision", "decisions")));
    }
    if !matches!(g.verdict, Verdict::Hands | Verdict::Waiting) && g.hands > 0 {
        parts.push(format!("+{} of yours", g.hands));
    }
    if g.heads_ups > 0 {
        parts.push(format!("+{}", plural(g.heads_ups, "heads-up", "heads-ups")));
    }
    parts.join(" · ")
}

pub fn roster(s: &Snapshot) -> Roster {
    let mut all = crate::model::glance(s);
    let most = all
        .iter()
        .map(ProjectGlance::open)
        .max()
        .unwrap_or(0)
        .max(1);
    let rank = |v: Verdict| Verdict::ALL.iter().position(|x| *x == v).unwrap_or(0);
    all.sort_by(|a, b| {
        rank(a.verdict)
            .cmp(&rank(b.verdict))
            .then(b.frees.cmp(&a.frees))
            .then(b.ready.cmp(&a.ready))
            .then(b.open().cmp(&a.open()))
            .then(a.project.cmp(&b.project))
    });
    let (waiting, rows): (Vec<_>, Vec<_>) =
        all.into_iter().partition(|g| g.verdict == Verdict::Waiting);
    Roster {
        rows,
        waiting,
        most,
    }
}

/// One lane of the board, in order.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Column<'a> {
    pub lane: Lane,
    pub title: &'static str,
    pub empty: &'static str,
    #[serde(serialize_with = "uuids")]
    pub cards: Vec<&'a Card>,
}

pub fn columns(s: &Snapshot) -> Vec<Column<'_>> {
    LANES
        .iter()
        .map(|&(lane, title, empty)| Column {
            lane,
            title,
            empty,
            cards: s.lane(lane),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::Zone;
    use crate::model::tests::NOW;

    fn demo() -> Snapshot {
        crate::demo::snapshot(NOW, Zone::Fixed(-6 * 3600))
    }

    #[test]
    fn the_desk_holds_every_card_of_yours_once() {
        let s = demo();
        let d = desk(&s);
        let shown = d.frees.len() + d.decisions.len() + d.hands.len();
        assert_eq!(shown, s.lane(Lane::Yours).len());
        assert_eq!(d.frees[0].title, "Playtest the lantern level");
        assert_eq!(d.most, 3);
        assert!(d.decisions.iter().all(|c| c.decision));
        assert_eq!(d.heads_ups.len(), 1);
        assert_eq!(d.heads_ups[0].title, "Batch the invoice export");
        let json = serde_json::to_value(&d).unwrap();
        assert_eq!(json["frees"][0], d.frees[0].uuid.as_str());
    }

    #[test]
    fn the_drawer_fits_its_rows() {
        let s = demo();
        let d = drawer(&s);
        assert!(d.decisions.len() <= 3);
        assert_eq!(d.decisions.len() + d.rest.len(), DRAWER_ROWS);
        assert_eq!(
            d.decisions.len() + d.rest.len() + d.more,
            s.lane(Lane::Yours).len()
        );
    }

    #[test]
    fn the_roster_puts_what_can_be_sent_first() {
        let s = demo();
        let r = roster(&s);
        let shown = r.rows.len() + r.waiting.len();
        assert_eq!(shown, crate::model::glance(&s).len());
        let rank = |v: Verdict| Verdict::ALL.iter().position(|x| *x == v).unwrap();
        assert!(
            r.rows
                .windows(2)
                .all(|w| rank(w[0].verdict) <= rank(w[1].verdict)),
            "rows keep the verdicts' order"
        );
        assert!(r.rows.iter().all(|g| g.verdict != Verdict::Waiting));
        assert!(r.waiting.iter().all(|g| g.verdict == Verdict::Waiting));
        assert!(r.rows.iter().all(|g| g.open() <= r.most));
        assert_eq!(r.rows[0].verdict, Verdict::Send);
        assert!(r.tally().contains("to send"));
        assert_eq!(
            r.headline(),
            (
                "3 projects have work an agent can take.".to_string(),
                Some("One has picks to take, 3 are running.".to_string())
            )
        );
        let atlas = r.rows.iter().find(|g| g.project == "atlas").unwrap();
        assert_eq!(counts(atlas), "2 ready · +2 of yours");
    }

    #[test]
    fn the_headline_counts_what_waits() {
        let h = headline(&demo());
        assert_eq!(h.count, "12 tasks wait on you.");
        assert_eq!(h.holding.as_deref(), Some("4 of them hold up 8 others."));
        assert_eq!(h.broke, None);
    }
}
