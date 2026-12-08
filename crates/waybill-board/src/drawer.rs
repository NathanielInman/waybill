//! The Desk drawer: a small layer-shell panel that opens from the bar icon.
//! What waits on the user, what it frees, and decisions answered in one
//! click, without going to the board.

use crate::charts::{self, Canvas};
use crate::shell::{Msg, World};
use crate::theme::{self, Rgba};
use crate::ui::{self, chip, hbox, label, vbox};
use crate::views::Tx;
use bar_anchor::Anchor;
use bar_anchor::drawer::{self as shelf, Close, Opening, ToggleAction};
use gtk::prelude::*;
use gtk::{gdk, glib};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc;
use std::time::Duration;
use waybill_core::clock;
use waybill_core::model::{Card, Snapshot};
use waybill_core::plan;
use waybill_core::say::{self, Action};

const WIDTH: f64 = 460.0;

pub struct Drawer {
    /// The layer surface, its placing, its motion and the click outside.
    shelf: Rc<shelf::Drawer>,
    lamp: gtk::Label,
    counts: gtk::Label,
    headline: gtk::Label,
    list: gtk::Box,
    spark: charts::Spark,
    today: gtk::Label,
    said: gtk::Label,
    snap: RefCell<Rc<Snapshot>>,
    world: Rc<World>,
    tx: Tx,
    wake: mpsc::Sender<()>,
}

/// Opens the board on a card, as its own window.
fn open_board(uuid: Option<&str>) {
    let board = std::env::current_exe().unwrap_or_else(|_| "waybill-board".into());
    let mut c = std::process::Command::new(board);
    if let Some(u) = uuid {
        c.args(["--card", u]);
    }
    // Waited for, or each click would leave a zombie behind.
    if let Ok(mut child) = c.spawn() {
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    }
}

impl Drawer {
    pub fn new(
        app: &gtk::Application,
        tx: Tx,
        world: World,
        wake: mpsc::Sender<()>,
        alone: bool,
    ) -> Rc<Drawer> {
        let panel = vbox(10);
        panel.add_css_class("panel");
        let header = hbox(10);
        let lamp = label("●", &["lamp", "go", "brand-lamp"]);
        header.append(&lamp);
        header.append(&label("WAYBILL", &["brand"]));
        let counts = label("", &["dim", "small"]);
        counts.set_hexpand(true);
        counts.set_ellipsize(gtk::pango::EllipsizeMode::End);
        header.append(&counts);
        let board = gtk::Button::with_label("Open the board");
        board.add_css_class("act");
        header.append(&board);
        panel.append(&header);

        let headline = ui::wrapped("", &["headline"], 3);
        panel.append(&headline);
        let list = vbox(5);
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(520)
            .child(&list)
            .build();
        panel.append(&scroll);

        let tile = hbox(12);
        tile.add_css_class("tile");
        let spark = Canvas::new(
            150,
            30,
            (vec![], theme::current().ok),
            |f, d: &(Vec<f32>, Rgba)| charts::spark(f, &d.0, d.1),
        );
        spark.area.set_valign(gtk::Align::Center);
        let today = ui::wrapped("", &["small"], 2);
        tile.append(&spark.area);
        tile.append(&today);
        panel.append(&tile);
        let said = label("", &["toast", "small"]);
        said.set_ellipsize(gtk::pango::EllipsizeMode::End);
        panel.append(&said);

        // A screenshot is a plain window the panel is centered in, as tall
        // as the window lets it be, and leaves the other apps' drawers alone.
        let options = shelf::Options {
            layer: !alone && shelf::layer_shell_available(),
            plain_size: (WIDTH as i32 + 120, 900),
            join_drawers: !alone,
            width: WIDTH,
            max_height: if alone { 1.0 } else { 0.8 },
            ..shelf::Options::new("waybill", "Waybill")
        };
        let shelf = shelf::Drawer::new(app, &panel, options);
        let d = Rc::new(Drawer {
            shelf,
            lamp,
            counts,
            headline,
            list,
            spark,
            today,
            said,
            snap: RefCell::new(Rc::new(Snapshot::default())),
            world: Rc::new(world),
            tx,
            wake,
        });
        d.shelf.on_close(|why| {
            if std::env::var_os("WAYBILL_TRACE").is_some() {
                eprintln!("waybill-board: drawer closes ({why:?})");
            }
        });
        let w = Rc::downgrade(&d);
        board.connect_clicked(move |_| {
            open_board(None);
            if let Some(d) = w.upgrade() {
                d.shelf.close(Close::Asked);
            }
        });
        let keys = gtk::EventControllerKey::new();
        let w = Rc::downgrade(&d);
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gdk::Key::Escape
                && let Some(d) = w.upgrade()
            {
                d.shelf.close(Close::Escape);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        d.shelf.window().add_controller(keys);
        d
    }

    pub fn window(&self) -> &gtk::ApplicationWindow {
        self.shelf.window()
    }

    pub fn handle(self: &Rc<Self>, msg: Msg) {
        match msg {
            Msg::Snapshot(s) => {
                let s = ui::after_read(&self.snap.borrow(), *s);
                *self.snap.borrow_mut() = Rc::new(s);
                if self.shelf.is_open() {
                    self.render();
                }
            }
            Msg::Toggle(anchor) => {
                if std::env::var_os("WAYBILL_TRACE").is_some() {
                    eprintln!(
                        "waybill-board: toggle, {} an anchor, drawer was {}",
                        if anchor.is_some() { "with" } else { "without" },
                        if self.shelf.is_open() {
                            "open"
                        } else {
                            "closed"
                        }
                    );
                }
                match self.shelf.toggle(true) {
                    ToggleAction::Hide => {
                        self.shelf.close(Close::Asked);
                    }
                    ToggleAction::Open | ToggleAction::Switch => self.show(anchor),
                    ToggleAction::Ignore => {}
                }
            }
            Msg::Open(uuid) => {
                open_board(Some(&uuid));
                self.shelf.close(Close::Asked);
            }
            Msg::Do(action) | Msg::Submit(action, _) => self.act(action),
            Msg::Did(result, _) => {
                match result {
                    Ok(said) => {
                        self.said.remove_css_class("error");
                        self.said.set_label(&said);
                    }
                    Err(e) => {
                        self.said.add_css_class("error");
                        self.said.set_label(&e);
                    }
                }
                let _ = self.wake.send(());
            }
            Msg::Restyle => {
                crate::app::restyle();
                self.render();
            }
            Msg::Close => {
                self.shelf.close(Close::Asked);
            }
            Msg::OtherDrawerOpened => {
                self.shelf.close(Close::OtherDrawer);
            }
            Msg::Reopen | Msg::New(_) | Msg::Present(_) | Msg::Said(_) => {}
        }
    }

    fn act(&self, action: Action) {
        let Some(desk) = self.world.desk.clone() else {
            self.said.add_css_class("error");
            self.said
                .set_label("This list is read-only here; nothing was written.");
            return;
        };
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let result = say::perform(&desk, action, clock::now()).map_err(|e| format!("{e:#}"));
            let _ = tx.send_blocking(Msg::Did(result, None));
        });
    }

    fn render(&self) {
        let s = self.snap.borrow().clone();
        let pal = theme::current();
        let p = &s.pulse;
        for c in ["go", "caution", "stop"] {
            self.lamp.remove_css_class(c);
        }
        let lamp = waybill_core::lamp::lamp(&s);
        self.lamp.add_css_class(match lamp.state {
            waybill_core::lamp::State::Calm => "go",
            waybill_core::lamp::State::NeedsYou => "caution",
            waybill_core::lamp::State::Alarm => "stop",
            waybill_core::lamp::State::Error => "stop",
        });
        // What the roster would say: where an agent can go, and what waits.
        let roster = plan::roster(&s);
        self.counts.set_label(&roster.tally());
        self.counts
            .set_tooltip_text(waybill_core::lamp::send_line(&s).as_deref());
        let head = plan::headline(&s);
        let mut text = match &s.error {
            Some(e) => ui::esc(&format!("The task list could not be read: {e}")),
            None => ui::esc(&head.count),
        };
        if let Some(broke) = &head.broke {
            text = format!(
                "<span foreground=\"{}\" weight=\"bold\">{}</span> {text}",
                pal.bad.hex(),
                ui::esc(broke)
            );
        }
        if let Some(holding) = &head.holding {
            text.push_str(&format!(
                " <span foreground=\"{}\">{}</span>",
                pal.warn.hex(),
                ui::esc(holding)
            ));
        }
        self.headline.set_markup(&text);

        ui::clear(&self.list);
        let drawer = plan::drawer(&s);
        // Alarms first: something broke, and it is not on the user's lane.
        for c in &drawer.alarms {
            self.list.append(&self.row(c));
        }
        // Then decisions: they are the ones a click here can settle.
        for c in &drawer.decisions {
            self.list.append(&self.row(c));
            let options = self.world.options(c);
            if !options.is_empty() {
                let strip = hbox(6);
                strip.add_css_class("options");
                for option in options.iter().take(3) {
                    let b = gtk::Button::with_label(option);
                    b.add_css_class("act");
                    b.add_css_class(if c.pick.as_ref() == Some(option) {
                        "pick"
                    } else {
                        "choice"
                    });
                    if let Some(l) = b.child().and_downcast::<gtk::Label>() {
                        l.set_ellipsize(gtk::pango::EllipsizeMode::End);
                        l.set_max_width_chars(18);
                    }
                    b.set_tooltip_text(Some(option));
                    let (tx, uuid, choice) = (self.tx.clone(), c.uuid.clone(), option.clone());
                    b.connect_clicked(move |_| {
                        let _ =
                            tx.send_blocking(Msg::Do(Action::Rule(uuid.clone(), choice.clone())));
                    });
                    strip.append(&b);
                }
                self.list.append(&strip);
            }
        }
        for c in &drawer.rest {
            self.list.append(&self.row(c));
        }
        if drawer.more > 0 {
            self.list.append(&label(
                &format!("and {} more on the board", drawer.more),
                &["dim", "small"],
            ));
        }

        let n = p.days.len();
        self.spark.set((
            p.days
                .iter()
                .skip(n.saturating_sub(14))
                .map(|d| d.done as f32)
                .collect(),
            pal.ok,
        ));
        let dropped = match p.dropped_week.total() {
            0 => String::new(),
            n => format!(" {n} dropped."),
        };
        self.today.set_label(&format!(
            "{} finished today, {} this week.{dropped} {} added.",
            p.lanes.done, p.done_week, p.added_week
        ));
    }

    fn row(&self, c: &Card) -> gtk::Button {
        let line = hbox(10);
        let mark = if c.alarm {
            label("●", &["stop"])
        } else if !c.frees.is_empty() {
            label(&c.frees.len().to_string(), &["big", "num", "caution"])
        } else if c.decision {
            label("◆", &["violet"])
        } else {
            label("■", &["caution", "small"])
        };
        mark.set_size_request(22, -1);
        mark.set_xalign(0.5);
        line.append(&mark);
        let mid = vbox(2);
        mid.set_hexpand(true);
        let title = label(&c.title, &["row-title"]);
        title.set_ellipsize(gtk::pango::EllipsizeMode::End);
        mid.append(&title);
        let meta = hbox(6);
        meta.append(&ui::project(&c.project));
        if let Some(p) = ui::priority(c.priority) {
            meta.append(&p);
        }
        if !c.frees.is_empty() {
            meta.append(&chip(&format!("frees {}", c.frees.len()), "caution"));
        }
        mid.append(&meta);
        line.append(&mid);
        let b = ui::row_button(&line, &["row"]);
        b.set_tooltip_text(Some("Open it on the board"));
        let (tx, uuid) = (self.tx.clone(), c.uuid.clone());
        b.connect_clicked(move |_| {
            let _ = tx.send_blocking(Msg::Open(uuid.clone()));
        });
        b
    }

    fn show(self: &Rc<Self>, anchor: Option<Anchor>) {
        let opening = self.shelf.open(anchor, |_| {
            self.said.set_label("");
            self.render();
        });
        if opening == Opening::Fresh {
            self.spark.play();
        }
    }

    /// Draws the panel into a PNG, then quits.
    pub fn shoot(self: &Rc<Self>, out: String, app: gtk::Application) {
        self.show(None);
        self.shelf
            .shoot(PathBuf::from(out), Duration::from_millis(1300), app);
    }
}

/// Listens for `waybill toggle`. Returns false when another drawer already
/// holds the socket.
pub fn listen(tx: Tx) -> bool {
    use std::io::{BufRead, BufReader};
    use std::os::unix::net::{UnixListener, UnixStream};
    let dir = waybill_core::paths::runtime_dir();
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("drawer.sock");
    if UnixStream::connect(&path).is_ok() {
        return false;
    }
    let _ = std::fs::remove_file(&path);
    let Ok(listener) = UnixListener::bind(&path) else {
        return false;
    };
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut line = String::new();
            if BufReader::new(stream).read_line(&mut line).is_err() {
                continue;
            }
            let Ok(value) = serde_json::from_str::<serde_json::Value>(&line) else {
                continue;
            };
            if let Some(anchor) = value.get("toggle") {
                let anchor = serde_json::from_value::<Anchor>(anchor.clone()).ok();
                if tx.send_blocking(Msg::Toggle(anchor)).is_err() {
                    return;
                }
            }
        }
    });
    true
}
