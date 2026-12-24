//! What the panel and the card beside it show. The same as the Mac app, down to the sizes.

use pivot_windows::rating::{Activity, score};
use pivot_windows::status::{Connection, Medium, Status};

use crate::canvas::{Align, Area, Color, Font, Pen, Tools};
use crate::client::Service;

pub const WIDTH: f32 = 240.;
const EDGE: f32 = 10.;
const GAP: f32 = 6.;
/// Of the content of a row from the ends of the row.
const INSET: f32 = 8.;
const ROW: f32 = 28.;
const TEXT: f32 = 13.;
const COLUMN: f32 = 28.;
const MARK: f32 = 16.;
const RING: f32 = 12.5;

pub const CARD_WIDTH: f32 = 260.;
const CARD_EDGE: f32 = 14.;
const LINE: f32 = 20.;

const ORANGE: Color = Color::new(1., 0.62, 0.04);
const BLEND: [Color; 3] = [
    Color::new(0.2, 0.78, 0.95),
    Color::new(0.3, 0.5, 1.),
    Color::new(0.66, 0.36, 1.),
];

/// What the pointer can be on.
#[derive(Debug, Clone, PartialEq)]
pub enum Spot {
    Automatic,
    Activity(Activity),
    Connection(String),
    Install,
    Settings,
    Quit,
}

#[derive(Debug, Clone, Copy)]
pub struct Look {
    pub dark: bool,
    /// Whether Windows blurs what is behind the window.
    pub glass: bool,
}

impl Look {
    fn ink(self) -> Color {
        if self.dark {
            Color::new(1., 1., 1.)
        } else {
            Color::new(0., 0., 0.).fade(0.9)
        }
    }

    fn faint(self) -> Color {
        self.ink().fade(0.6)
    }

    fn paper(self) -> Color {
        let (paper, over_glass) = if self.dark {
            (Color::new(0.13, 0.13, 0.15), 0.45)
        } else {
            (Color::new(0.96, 0.96, 0.97), 0.5)
        };
        paper.fade(if self.glass { over_glass } else { 1. })
    }
}

pub struct View<'a> {
    pub service: &'a Service,
    pub hovered: Option<&'a Spot>,
    /// The connection a click asked for, until Windows uses it.
    pub pending: Option<&'a str>,
    pub message: Option<&'a str>,
    /// Where the light around the connection in use is, if it moves.
    pub turn: Option<f32>,
    pub look: Look,
}

/// Where everything goes. Made without drawing, because the window has to have its size first.
pub struct Plan {
    pub height: f32,
    pub spots: Vec<(Area, Spot)>,
    notices: Vec<(Area, String, bool)>,
    line: f32,
}

impl Plan {
    pub fn at(&self, point: (f32, f32)) -> Option<&Spot> {
        let mut spots = self.spots.iter();
        spots
            .find(|(area, _)| area.contains(point))
            .map(|(_, spot)| spot)
    }

    pub fn area(&self, wanted: &Spot) -> Option<Area> {
        let mut spots = self.spots.iter();
        spots
            .find(|(_, spot)| spot == wanted)
            .map(|(area, _)| *area)
    }
}

fn row(y: f32) -> Area {
    Area::new(EDGE, y, WIDTH - 2. * EDGE, ROW)
}

/// Of the icon at the start of a row.
fn icon_area(row: Area) -> Area {
    Area::new(row.x + INSET, row.y, 20., row.height)
}

fn mark_area(row: Area) -> Area {
    Area::new(row.x + row.width - INSET - MARK, row.y, MARK, row.height)
}

fn column_area(row: Area, column: usize) -> Area {
    let from_end = (Activity::ALL.len() - column) as f32 * (COLUMN + GAP);
    Area::new(mark_area(row).x - from_end, row.y, COLUMN, row.height)
}

pub fn plan(tools: &Tools, view: &View) -> Plan {
    let mut y = EDGE;
    let mut spots = Vec::new();
    let mut notices = Vec::new();
    let mut say = |y: &mut f32, text: &str, warns: bool| {
        let width = WIDTH - 2. * (EDGE + INSET) - 24.;
        let height = tools.height(text, TEXT, width);
        notices.push((
            Area::new(EDGE + INSET, *y, width + 24., height),
            text.to_owned(),
            warns,
        ));
        *y += height + GAP;
    };
    match view.service {
        Service::Running(status) if status.shown().next().is_some() => {
            let header = row(y);
            let (x, middle) = icon_area(header).center();
            spots.push((Area::new(x - 13., middle - 13., 26., 26.), Spot::Automatic));
            for (column, activity) in Activity::ALL.into_iter().enumerate() {
                spots.push((column_area(header, column), Spot::Activity(activity)));
            }
            y += ROW + GAP;
            for connection in status.shown() {
                let name = connection.report.interface.clone();
                spots.push((row(y), Spot::Connection(name)));
                y += ROW + GAP;
            }
        }
        Service::Running(_) => say(&mut y, "No connection to the internet", false),
        Service::NotRunning => {
            spots.push((
                Area::new(WIDTH - EDGE - INSET - 64., y, 64., ROW),
                Spot::Install,
            ));
            y += ROW + GAP;
        }
        Service::Failed(reason) => say(&mut y, &sentence(reason), true),
        Service::Unknown => y += ROW + GAP,
    }
    if let Service::Running(Status {
        problem: Some(problem),
        ..
    }) = view.service
    {
        say(&mut y, problem, true);
    }
    if let Some(message) = view.message {
        say(&mut y, message, false);
    }
    let line = y;
    y += 1. + GAP;
    let footer = row(y);
    let (x, middle) = icon_area(footer).center();
    spots.push((Area::new(x - 14., middle - 14., 28., 28.), Spot::Settings));
    let (x, _) = mark_area(footer).center();
    spots.push((Area::new(x - 14., middle - 14., 28., 28.), Spot::Quit));
    Plan {
        height: y + ROW + EDGE - 2.,
        spots,
        notices,
        line,
    }
}

fn sentence(text: &str) -> String {
    let mut letters = text.chars();
    let first = letters.next().map(|c| c.to_uppercase().to_string());
    format!("{}{}.", first.unwrap_or_default(), letters.as_str())
}

pub fn draw(pen: &Pen, plan: &Plan, view: &View) {
    let look = view.look;
    let whole = Area::new(0., 0., WIDTH, plan.height);
    pen.fill(whole, 0., look.paper());
    for (area, spot) in &plan.spots {
        let hovered = view.hovered == Some(spot);
        match spot {
            Spot::Automatic => {
                if hovered {
                    pen.fill(*area, area.width / 2., look.ink().fade(0.1));
                }
                let on = matches!(view.service, Service::Running(s) if s.automatic);
                let faint = [look.faint(); 2];
                pen.wand(area.center(), if on { &BLEND } else { &faint });
            }
            Spot::Activity(activity) => {
                pen.icon(symbol(*activity), 15., *area, look.faint());
            }
            Spot::Connection(name) => {
                if hovered {
                    pen.fill(*area, 8., look.ink().fade(0.08));
                }
                if let Service::Running(status) = view.service
                    && let Some(connection) = find(status, name)
                {
                    draw_connection(pen, *area, connection, status, view);
                }
            }
            Spot::Install => {
                let title = Area::new(EDGE + INSET, area.y, 140., area.height);
                let text = "Pivot isn’t running";
                pen.text(text, Font::Bold, TEXT, title, Align::Left, look.ink());
                let lit = if hovered { 0.16 } else { 0.1 };
                pen.fill(*area, 6., look.ink().fade(lit));
                pen.text("Start", Font::Text, TEXT, *area, Align::Center, look.ink());
            }
            Spot::Settings | Spot::Quit => {
                if hovered {
                    pen.fill(*area, 6., look.ink().fade(0.08));
                }
                let icon = if *spot == Spot::Quit {
                    '\u{E7E8}'
                } else {
                    '\u{E713}'
                };
                pen.icon(icon, 15., *area, look.faint());
            }
        }
    }
    for (area, text, warns) in &plan.notices {
        let icon = Area::new(area.x, area.y, 16., TEXT * 1.4);
        if *warns {
            pen.icon('\u{E7BA}', 14., icon, ORANGE);
        } else {
            pen.icon('\u{E946}', 14., icon, look.faint());
        }
        let rest = Area::new(area.x + 24., area.y, area.width - 24., area.height);
        pen.paragraph(text, TEXT, rest, look.ink());
    }
    let line = Area::new(EDGE, plan.line, WIDTH - 2. * EDGE, 1.);
    pen.fill(line, 0., look.ink().fade(0.12));
}

pub fn find<'a>(status: &'a Status, name: &str) -> Option<&'a Connection> {
    let mut all = status.connections.iter();
    all.find(|c| c.report.interface == name)
}

fn draw_connection(pen: &Pen, area: Area, link: &Connection, status: &Status, view: &View) {
    let look = view.look;
    let steady = view.pending.is_some() || !link.report.alive;
    let fade = if steady { 0.5 } else { 1. };
    let icon = icon_area(area);
    if link.report.primary {
        let turn = view.turn.filter(|_| !steady);
        pen.ring(icon.center(), RING, turn, look.ink().fade(fade));
    }
    let color = score(&link.report).map_or(look.faint(), |score| shade(score, look.dark));
    pen.icon(medium(link.medium), 14., icon, color.fade(fade));
    for (column, activity) in Activity::ALL.into_iter().enumerate() {
        if let Some(rating) = activity.rating(&link.report) {
            let middle = column_area(area, column).center();
            dots(pen, middle, rating, look.ink().fade(fade));
        }
    }
    let better = status.recommendation.as_ref();
    let mark = mark_area(area);
    if view.pending == Some(link.report.interface.as_str()) {
        pen.icon('\u{E895}', 12., mark, look.faint());
    } else if better.is_some_and(|b| b.interface == link.report.interface) {
        pen.icon('\u{E735}', 12., mark, look.faint());
    }
}

/// From green to red. Yellow and light green are hard to see on a light panel.
fn shade(score: f64, dark: bool) -> Color {
    let (saturation, brightness) = if dark { (0.75, 0.85) } else { (0.9, 0.6) };
    Color::from_hue(0.33 * score as f32, saturation, brightness)
}

fn dots(pen: &Pen, (x, y): (f32, f32), rating: u8, color: Color) {
    for place in 1..=5u8 {
        let shade = if place <= rating { 0.7 } else { 0.18 };
        let x = x + (f32::from(place) - 3.) * 6.;
        pen.dot((x, y), 2., color.fade(shade));
    }
}

pub fn medium(medium: Medium) -> char {
    match medium {
        Medium::Cable => '\u{E839}',
        Medium::Wifi => '\u{E701}',
        Medium::Phone => '\u{E8EA}',
    }
}

fn symbol(activity: Activity) -> char {
    match activity {
        Activity::Browsing => '\u{E774}',
        Activity::Gaming => '\u{E7FC}',
        Activity::Streaming => '\u{E714}',
        Activity::Calls => '\u{E77B}',
    }
}

/// Bytes per second.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Traffic {
    pub down: f64,
    pub up: f64,
}

pub enum Card {
    /// What something in the panel does.
    Hint(String),
    Connection(Box<Connection>, Option<Traffic>),
}

impl Card {
    pub fn hint(spot: &Spot, service: &Service) -> Option<Self> {
        let automatic = matches!(service, Service::Running(s) if s.automatic);
        let text = match spot {
            Spot::Automatic if automatic => {
                "Automatic is on. Pivot keeps you on the steadiest connection. Click to choose \
                 one yourself."
            }
            Spot::Automatic => {
                "Automatic is off. Click to let Pivot keep you on the steadiest connection."
            }
            Spot::Activity(activity) => activity.title(),
            Spot::Settings => "Settings",
            Spot::Quit => "Close this icon. Pivot’s service keeps running.",
            Spot::Connection(_) | Spot::Install => return None,
        };
        Some(Self::Hint(text.into()))
    }

    pub fn size(&self, tools: &Tools) -> (f32, f32) {
        match self {
            Self::Hint(text) => {
                let width = tools.width(text, Font::Text, TEXT).min(CARD_WIDTH - 24.);
                (width + 25., tools.height(text, TEXT, width + 1.) + 16.)
            }
            Self::Connection(link, traffic) => {
                let lines = lines(link, *traffic).len() as f32 * LINE;
                let ratings = if rates(link) {
                    17. + Activity::ALL.len() as f32 * LINE
                } else {
                    0.
                };
                (CARD_WIDTH, 2. * CARD_EDGE + 28. + lines + ratings)
            }
        }
    }

    pub fn draw(&self, pen: &Pen, look: Look) {
        let (width, height) = self.size(pen.tools);
        pen.fill(Area::new(0., 0., width + 1., height + 1.), 0., look.paper());
        let (link, traffic) = match self {
            Self::Hint(text) => {
                let area = Area::new(12., 8., width - 24., height - 16.);
                return pen.paragraph(text, TEXT, area, look.ink());
            }
            Self::Connection(link, traffic) => (link, *traffic),
        };
        let inner = width - 2. * CARD_EDGE;
        let at = |y: f32| Area::new(CARD_EDGE, y, inner, LINE);
        let head = at(CARD_EDGE);
        let icon = Area::new(head.x, head.y, 18., head.height);
        pen.icon(medium(link.medium), 16., icon, look.ink());
        let state = match (link.report.alive, link.report.primary) {
            (false, _) => "Not answering",
            (true, true) => "In use",
            (true, false) if link.report.limited_bps.is_some() => "Too slow",
            (true, false) => "Ready",
        };
        let room = inner - 26. - pen.tools.width(state, Font::Text, TEXT) - 8.;
        let name = Area::new(head.x + 26., head.y, room, head.height);
        let title = shorten(pen.tools, &link.title, room);
        pen.text(&title, Font::Bold, 14., name, Align::Left, look.ink());
        pen.text(state, Font::Text, TEXT, head, Align::Right, look.faint());
        let mut y = CARD_EDGE + 28.;
        for (label, value) in lines(link, traffic) {
            pen.text(label, Font::Text, TEXT, at(y), Align::Left, look.faint());
            pen.text(&value, Font::Text, TEXT, at(y), Align::Right, look.ink());
            y += LINE;
        }
        if !rates(link) {
            return;
        }
        pen.fill(
            Area::new(CARD_EDGE, y + 8., inner, 1.),
            0.,
            look.ink().fade(0.12),
        );
        y += 17.;
        for activity in Activity::ALL {
            let line = at(y);
            let icon = Area::new(line.x, line.y, 18., line.height);
            pen.icon(symbol(activity), 15., icon, look.faint());
            let title = Area::new(line.x + 28., line.y, inner, line.height);
            pen.text(
                activity.title(),
                Font::Text,
                TEXT,
                title,
                Align::Left,
                look.ink(),
            );
            if let Some(rating) = activity.rating(&link.report) {
                let middle = (line.x + inner - 14., line.center().1);
                dots(pen, middle, rating, look.ink());
            }
            y += LINE;
        }
    }
}

fn shorten(tools: &Tools, text: &str, room: f32) -> String {
    let letters: Vec<char> = text.chars().collect();
    let fits = |shown: &String| tools.width(shown, Font::Bold, 14.) <= room;
    let cut = |count: usize| {
        let start: String = letters[..count].iter().collect();
        format!("{}…", start.trim_end())
    };
    let whole = text.to_owned();
    if fits(&whole) {
        return whole;
    }
    let shorter = (1..letters.len()).rev().map(cut);
    shorter.into_iter().find(fits).unwrap_or(whole)
}

fn rates(link: &Connection) -> bool {
    Activity::Browsing.rating(&link.report).is_some()
}

fn lines(link: &Connection, traffic: Option<Traffic>) -> Vec<(&'static str, String)> {
    let mut lines = Vec::new();
    let ms = |us: u32| us.div_ceil(1000);
    let report = &link.report;
    if report.alive {
        if let Some(usage) = &report.everyday {
            let lost = f64::from(usage.lost) * 100. / f64::from(usage.samples.max(1));
            let lost = format!("{lost:.1}");
            lines.push(("Ping", format!("{} ms", ms(usage.typical_us))));
            lines.push(("Slowest pings", format!("{} ms", ms(usage.slow_us))));
            lines.push(("Jitter", format!("{} ms", ms(usage.jitter_us))));
            lines.push(("Lost", format!("{}%", lost.trim_end_matches(".0"))));
        }
        match (report.median_us, report.slow_us) {
            (Some(typical), Some(slow)) => {
                let range = format!("{}–{} ms", ms(typical), ms(slow));
                lines.push(("All servers", range));
            }
            _ => lines.push(("Ping", "Measuring".into())),
        }
        if let Some(limited) = report.limited_bps {
            lines.push(("Internet speed", speed(limited as f64)));
        }
    }
    if let Some(traffic) = traffic {
        lines.push(("Downloading", speed(traffic.down * 8.)));
        lines.push(("Uploading", speed(traffic.up * 8.)));
    }
    // What a phone gives is the speed of its cable.
    if link.medium != Medium::Phone && link.link_speed > 0 {
        lines.push(("Link speed", speed(link.link_speed as f64)));
    }
    lines.push(("Address", link.address.clone()));
    lines
}

fn speed(bits: f64) -> String {
    match bits {
        ..1e3 => "0 kbit/s".into(),
        ..1e6 => format!("{:.0} kbit/s", bits / 1e3),
        ..1e8 => format!("{:.1} Mbit/s", bits / 1e6),
        _ => format!("{:.0} Mbit/s", bits / 1e6),
    }
}
