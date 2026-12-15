use super::{Color, TileView};
use crate::usage::LimitWindow;

/// Only the time-dependent values visible on the current page affect a repaint.
#[derive(Default, PartialEq, Eq)]
pub(super) struct Timing {
    pub page: usize,
    pub pages: usize,
    pub windows: [WindowTime; 2],
    pub expiry: Option<(Countdown, Color)>,
}

impl Timing {
    pub fn at(view: &TileView, now: i64) -> Self {
        let TileView::Limits {
            snapshot,
            codex_credits,
            ..
        } = view
        else {
            return Self::default();
        };
        // Each page lasts two repaint ticks on the normal four-second cadence.
        let pages = snapshot.windows.len().div_ceil(2).max(1);
        let page = ((now.max(0) as u64 / 8) % pages as u64) as usize;
        let mut windows = [WindowTime::default(); 2];
        for (slot, window) in windows.iter_mut().zip(&snapshot.windows[page * 2..]) {
            *slot = WindowTime::at(window, now);
        }
        let expiry = snapshot
            .reset_credits
            .as_ref()
            .filter(|_| *codex_credits)
            .and_then(|credits| credits.earliest_expires_at)
            .map(|at| {
                let left = at.saturating_sub(now);
                (Countdown::new(left), reset_expiry_color(left))
            });
        Self {
            page,
            pages,
            windows,
            expiry,
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct WindowTime {
    pub marker: Option<u8>,
    pub reset: Option<Countdown>,
}

impl WindowTime {
    pub fn at(window: &LimitWindow, now: i64) -> Self {
        Self {
            marker: window.time_remaining_percent(now),
            reset: window
                .resets_at
                .map(|at| Countdown::new(at.saturating_sub(now))),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Countdown {
    Now,
    Minutes(i64),
    Hours(i64, i64),
    Days(i64, i64),
}

impl Countdown {
    pub fn new(seconds: i64) -> Self {
        match seconds {
            ..=0 => Self::Now,
            1..3600 => Self::Minutes((seconds / 60).max(1)),
            3600..86400 => Self::Hours(seconds / 3600, seconds / 60 % 60),
            _ => Self::Days(seconds / 86400, seconds / 3600 % 24),
        }
    }

    pub fn label(self) -> String {
        match self {
            Self::Now => "NOW".to_owned(),
            Self::Minutes(m) => format!("{m}M"),
            Self::Hours(h, 0) => format!("{h}H"),
            Self::Hours(h, m) => format!("{h}H {m}M"),
            Self::Days(d, 0) => format!("{d}D"),
            Self::Days(d, h) => format!("{d}D {h}H"),
        }
    }
}

fn reset_expiry_color(remaining_seconds: i64) -> Color {
    match remaining_seconds {
        ..=86_400 => Color::Red,
        86_401..=604_800 => Color::Amber,
        _ => Color::Green,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn formats_reset_countdowns_as_days_hours_and_minutes() {
        let countdown_label = |seconds| Countdown::new(seconds).label();
        assert_eq!(countdown_label(3 * 86_400 + 4 * 3_600), "3D 4H");
        assert_eq!(countdown_label(2 * 86_400), "2D");
        assert_eq!(countdown_label(7 * 3_600), "7H");
        assert_eq!(countdown_label(5 * 3_600), "5H");
        assert_eq!(countdown_label(5 * 3_600 - 1), "4H 59M");
        assert_eq!(countdown_label(3_660), "1H 1M");
        assert_eq!(countdown_label(3_600), "1H");
        assert_eq!(countdown_label(86_399), "23H 59M");
        assert_eq!(countdown_label(86_400), "1D");
        assert_eq!(countdown_label(3_599), "59M");
        assert_eq!(countdown_label(60), "1M");
        assert_eq!(countdown_label(1), "1M");
        assert_eq!(countdown_label(0), "NOW");
    }

    #[test]
    fn changes_reset_expiry_urgency_as_time_runs_out() {
        assert_eq!(reset_expiry_color(8 * 86_400), Color::Green);
        assert_eq!(reset_expiry_color(7 * 86_400), Color::Amber);
        assert_eq!(reset_expiry_color(86_401), Color::Amber);
        assert_eq!(reset_expiry_color(86_400), Color::Red);
        assert_eq!(reset_expiry_color(0), Color::Red);
    }
}
