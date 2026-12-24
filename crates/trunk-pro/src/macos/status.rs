//! What the icon and its menu say ([`Now`]).

use std::sync::atomic::Ordering;

use trunk_app::protocol::Phase;
use trunk_recorder_plugin::Level;

use crate::runtime::Ctx;

/// How the recorder is.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Now {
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
    pub fn of(ctx: &Ctx, not_started: Option<String>) -> Now {
        let (phase, error) = {
            let p = ctx.phase.lock().unwrap();
            (p.phase, p.error.clone())
        };
        let levels: Vec<Level> = ctx.problems.lock().unwrap().all().iter().map(|p| p.level).filter(|&l| l >= Level::Warning).collect();
        Now { phase, calls: ctx.calls_now.load(Ordering::Relaxed), problems: levels.len(), worst: levels.into_iter().max(), error: error.or(not_started).filter(|_| phase == Phase::Idle) }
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
            Some(e) => Some(short(e)),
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

/// Of a long message, its start: a menu is as wide as its widest line.
fn short(s: &str) -> String {
    const MOST: usize = 60;
    let line = s.lines().next().unwrap_or("");
    if line.chars().count() <= MOST { line.into() } else { format!("{}…", line.chars().take(MOST).collect::<String>().trim_end()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_menu_says_how_the_recording_is() {
        let at = |phase, calls| Now { phase, calls, ..Default::default() }.line();
        assert_eq!([at(Phase::Idle, 0), at(Phase::Running, 0), at(Phase::Running, 1), at(Phase::Running, 3)], ["Not recording", "Recording", "Recording · 1 call", "Recording · 3 calls"]);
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
        assert_eq!(Now::of(&ctx, Some("no radio".into())).trouble().as_deref(), Some("no radio"));
        ctx.set_phase(Phase::Running, None, false);
        ctx.calls_now.store(2, Ordering::Relaxed);
        let now = Now::of(&ctx, Some("no radio".into()));
        assert_eq!((now.line().as_str(), now.error), ("Recording · 2 calls", None), "recording since: that Start's failure is past");
        ctx.set_phase(Phase::Idle, None, false);
        assert_eq!(Now::of(&ctx, None), Now::default(), "no calls once stopped");
    }
}
