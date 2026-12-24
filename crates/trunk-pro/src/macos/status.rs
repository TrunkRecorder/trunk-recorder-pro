//! What the icon and its menu say ([`Now`]).

use std::sync::atomic::Ordering;

use trunk_app::protocol::Phase;
use trunk_recorder_plugin::Level;

use crate::runtime::Ctx;

/// How the recorder is.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Now {
    /// What it's called (`server.name`), if anything, and its port: which one it is, of several here.
    pub name: String,
    pub port: u16,
    /// Another is open as the app on this Mac, with an icon of its own.
    pub others: bool,
    pub phase: Phase,
    /// Calls on the air.
    pub calls: usize,
    /// The dashboard's problems, from warnings up, and the most serious one's level.
    pub problems: usize,
    pub worst: Option<Level>,
    /// Why it isn't recording, when it should be.
    pub error: Option<String>,
}

/// The menu bar's picture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mark {
    /// Greyed: not recording.
    Idle,
    Recording,
    /// With a dot: something's wrong.
    Trouble,
}

impl Now {
    /// As the recorder is now; `not_started`: why the menu's own Start didn't.
    pub fn of(ctx: &Ctx, not_started: Option<String>, others: bool) -> Now {
        let name = ctx.config.lock().unwrap().server.name.trim().to_string();
        let (phase, error) = {
            let p = ctx.phase.lock().unwrap();
            (p.phase, p.error.clone())
        };
        let levels: Vec<Level> = ctx.problems.lock().unwrap().all().iter().map(|p| p.level).filter(|&l| l >= Level::Warning).collect();
        Now { name, port: ctx.interfaces.builtin_port(), others, phase, calls: ctx.calls_now.load(Ordering::Relaxed), problems: levels.len(), worst: levels.into_iter().max(), error: error.or(not_started).filter(|_| phase == Phase::Idle) }
    }

    /// Under the mark: which recorder it is, while there are others to tell it from. Brief, the menu bar
    /// having little room: the menu and the tooltip have it in full ([`Now::heading`]).
    pub fn label(&self) -> Option<String> {
        self.others.then(|| if self.name.is_empty() { self.port.to_string() } else { brief(&self.name) })
    }

    /// The menu's heading: its name, and its port too among others (two can have one name).
    pub fn heading(&self) -> Option<String> {
        match (self.name.is_empty(), self.others) {
            (true, false) => None,
            (true, true) => Some(format!("Port {}", self.port)),
            (false, false) => Some(short(&self.name, 60)),
            (false, true) => Some(format!("{} · port {}", short(&self.name, 60), self.port)),
        }
    }

    pub fn line(&self) -> String {
        match self.phase {
            Phase::Idle => "Not recording".into(),
            Phase::Starting => "Starting…".into(),
            Phase::Stopping => "Stopping…".into(),
            Phase::Running if self.calls == 0 => "Recording".into(),
            Phase::Running => format!("Recording · {}", count(self.calls, "call")),
        }
    }

    /// What's wrong, if anything: the menu's second line, which opens the dashboard.
    pub fn trouble(&self) -> Option<String> {
        match &self.error {
            Some(e) => Some(short(e, 60)),
            None => (self.problems > 0).then(|| count(self.problems, "problem")),
        }
    }

    pub fn mark(&self) -> Mark {
        if self.error.is_some() || self.worst >= Some(Level::Error) {
            Mark::Trouble
        } else if self.phase == Phase::Idle {
            Mark::Idle
        } else {
            Mark::Recording
        }
    }
}

fn count(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

/// A name in a few letters: whole if it's short, else its words' initials (short ones in capitals, like DC
/// or EMS, whole), or one long word's start.
fn brief(name: &str) -> String {
    const MOST: usize = 6;
    if name.chars().count() <= MOST {
        return name.into();
    }
    let words: Vec<&str> = name.split_whitespace().collect();
    if let [word] = words[..] {
        return format!("{}…", word.chars().take(MOST - 1).collect::<String>());
    }
    let initials = |w: &str| if w.len() <= 3 && w.chars().all(char::is_uppercase) { w.into() } else { w.chars().take(1).collect::<String>() };
    words.into_iter().map(initials).collect::<String>().chars().take(MOST).collect()
}

/// Of a long text, its first `most` characters: a menu is as wide as its widest line.
fn short(s: &str, most: usize) -> String {
    let line = s.lines().next().unwrap_or("");
    if line.chars().count() <= most { line.into() } else { format!("{}…", line.chars().take(most).collect::<String>().trim_end()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_menu_says_how_the_recording_is() {
        let at = |phase, calls| Now { phase, calls, ..Default::default() }.line();
        assert_eq!([at(Phase::Idle, 0), at(Phase::Running, 0), at(Phase::Running, 1), at(Phase::Running, 3)], ["Not recording", "Recording", "Recording · 1 call", "Recording · 3 calls"]);
    }

    /// One recorder's icon stands alone; of several, each says which it is, named or not.
    #[test]
    fn several_recorders_are_told_apart() {
        let now = |name: &str, others| Now { name: name.into(), port: 8081, others, ..Default::default() };
        let said = |n: Now| (n.label(), n.heading());
        assert_eq!(said(now("", false)), (None, None));
        assert_eq!(said(now("County", false)), (None, Some("County".into())));
        assert_eq!(said(now("County", true)), (Some("County".into()), Some("County · port 8081".into())));
        assert_eq!(said(now("", true)), (Some("8081".into()), Some("Port 8081".into())));
        let brief = |name| now(name, true).label().unwrap();
        assert_eq!([brief("DC Fire"), brief("Baltimore"), brief("County EMS"), brief("Montgomery County Fire")], ["DCF", "Balti…", "CEMS", "MCF"]);
    }

    /// A warning is in the menu; an error, or a Start that failed, is on the icon too.
    #[test]
    fn whats_wrong_shows_by_how_bad_it_is() {
        let now = Now { phase: Phase::Running, ..Default::default() };
        assert_eq!((now.mark(), now.trouble()), (Mark::Recording, None));
        let warned = Now { problems: 1, worst: Some(Level::Warning), ..now.clone() };
        assert_eq!((warned.mark(), warned.trouble()), (Mark::Recording, Some("1 problem".into())));
        let bad = Now { problems: 2, worst: Some(Level::Error), ..now };
        assert_eq!((bad.mark(), bad.trouble()), (Mark::Trouble, Some("2 problems".into())));
        let idle = Now::default();
        assert_eq!(idle.mark(), Mark::Idle);
        let failed = Now { error: Some(format!("{}\nmore", "é".repeat(80))), ..idle };
        assert_eq!((failed.mark(), failed.trouble()), (Mark::Trouble, Some(format!("{}…", "é".repeat(60)))));
    }

    #[test]
    fn it_reads_the_recorders_state() {
        let dir = crate::db::TestDir::new("mac-status");
        let ctx = crate::runtime::test_ctx(&dir);
        assert_eq!(Now::of(&ctx, Some("no radio".into()), false).trouble().as_deref(), Some("no radio"));
        ctx.set_phase(Phase::Running, None, false);
        ctx.calls_now.store(2, Ordering::Relaxed);
        let now = Now::of(&ctx, Some("no radio".into()), false);
        assert_eq!((now.line().as_str(), now.error), ("Recording · 2 calls", None), "recording since: that Start's failure is past");
        ctx.set_phase(Phase::Idle, None, false);
        let port = ctx.interfaces.builtin_port();
        assert_eq!(Now::of(&ctx, None, false), Now { port, ..Default::default() }, "no calls once stopped");
        ctx.config.lock().unwrap().server.name = " Attic ".into();
        assert_eq!(Now::of(&ctx, None, true).heading(), Some(format!("Attic · port {port}")));
    }
}
