use serde::Serialize;

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LimitWindow {
    pub name: Option<String>,
    pub remaining_percent: u8,
    pub duration_minutes: Option<u64>,
    pub resets_at: Option<i64>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct ResetCredits {
    pub available_count: u64,
    pub earliest_expires_at: Option<i64>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct UsageSnapshot {
    pub windows: Vec<LimitWindow>,
    pub reset_credits: Option<ResetCredits>,
}

impl LimitWindow {
    pub fn label(&self) -> String {
        if let Some(name) = &self.name {
            return name.clone();
        }
        let Some(minutes) = self.duration_minutes else {
            return "Limit".to_owned();
        };
        if minutes >= 1_440 {
            let days = minutes / 1_440 + u64::from(minutes % 1_440 >= 720);
            return format!("{days}d");
        }
        if minutes >= 60 {
            let prefix = if minutes.is_multiple_of(60) { "" } else { "~" };
            return format!("{prefix}{}h", (minutes + 30) / 60);
        }
        format!("{minutes}m")
    }

    pub fn time_remaining_percent(&self, now: i64) -> Option<u8> {
        let minutes = self.duration_minutes.filter(|&minutes| minutes > 0)?;
        let seconds_left = self.resets_at?.saturating_sub(now);
        let share = seconds_left as f64 / (minutes as f64 * 60.0);
        Some((share.clamp(0.0, 1.0) * 100.0).round() as u8)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_durations() {
        for (duration_minutes, expected) in [
            (Some(300), "5h"),
            (Some(90), "~2h"),
            (Some(10_080), "7d"),
            (Some(43_800), "30d"),
            (Some(45), "45m"),
            (None, "Limit"),
        ] {
            let window = LimitWindow {
                name: None,
                remaining_percent: 0,
                duration_minutes,
                resets_at: None,
            };
            assert_eq!(window.label(), expected);
        }
    }
}
