use std::ffi::OsStr;

use serde_json::Value;
use tokio::process::Command;

use super::ProviderError;
use super::command::{CommandError, output};
use crate::usage::{LimitWindow, UsageSnapshot};

pub(super) async fn fetch() -> Result<UsageSnapshot, ProviderError> {
    fetch_with(OsStr::new("muse")).await
}

async fn fetch_with(binary: &OsStr) -> Result<UsageSnapshot, ProviderError> {
    let mut command = Command::new(binary);
    command.args(["usage", "--json"]);
    let response = output(command).await.map_err(|error| match error {
        CommandError::NotFound => ProviderError::Unavailable("Install Muse Code to read usage"),
        _ => ProviderError::Offline,
    })?;
    if !response.status.success() {
        let diagnostic = String::from_utf8_lossy(&response.stderr);
        if diagnostic.contains("not logged in") || diagnostic.contains("muse login") {
            return Err(ProviderError::SignIn("Run muse login"));
        }
        return Err(ProviderError::Unavailable(
            "Muse could not read usage. Check muse usage --json",
        ));
    }
    let value = serde_json::from_slice(&response.stdout)
        .map_err(|_| ProviderError::Unavailable("Muse returned invalid usage data"))?;
    normalize(&value)
}

fn normalize(value: &Value) -> Result<UsageSnapshot, ProviderError> {
    let allowance = &value["allowance"];
    if allowance.is_null() && value["reason"].as_str() == Some("api_key") {
        return Err(ProviderError::Unavailable(
            "Muse API keys have no subscription allowance",
        ));
    }
    let mut windows = Vec::new();
    for (field, default_minutes) in [("window", 300), ("weekly", 10_080)] {
        let meter = &allowance[field];
        if meter.is_null() {
            continue;
        }
        let used = meter["usedPercent"]
            .as_u64()
            .ok_or(ProviderError::Unavailable(
                "Muse returned an invalid allowance",
            ))?;
        windows.push(LimitWindow {
            name: None,
            remaining_percent: 100 - used.min(100) as u8,
            duration_minutes: Some(
                meter["windowDurationMins"]
                    .as_u64()
                    .filter(|&m| m > 0)
                    .unwrap_or(default_minutes),
            ),
            resets_at: meter["resetsAtMs"].as_i64().map(|ms| ms / 1_000),
        });
    }
    if windows.is_empty() {
        return Err(ProviderError::Unavailable(
            "Muse did not report a subscription allowance",
        ));
    }
    Ok(UsageSnapshot {
        windows,
        reset_credits: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn converts_cli_milliseconds_and_handles_over_quota() {
        let snapshot = normalize(&json!({"schemaVersion":1,"allowance":{
            "window":{"usedPercent":107,"windowDurationMins":240,"resetsAtMs":1_792_720_001_765i64},
            "weekly":{"usedPercent":0,"resetsAtMs":1_792_800_000_000i64}
        }}))
        .unwrap();
        assert_eq!(snapshot.windows[0].remaining_percent, 0);
        assert_eq!(snapshot.windows[0].duration_minutes, Some(240));
        assert_eq!(snapshot.windows[0].resets_at, Some(1_792_720_001));
        assert_eq!(snapshot.windows[1].remaining_percent, 100);
        assert_eq!(snapshot.windows[1].duration_minutes, Some(10_080));
    }

    #[test]
    fn absent_allowance_and_invalid_meter_never_report_remaining_quota() {
        assert!(normalize(&json!({"allowance":null,"reason":"api_key"})).is_err());
        assert!(normalize(&json!({"allowance":{"weekly":{}}})).is_err());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn queries_only_allowance_through_the_cli() {
        let executable = OsStr::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/fake-muse.sh"
        ));
        assert_eq!(
            fetch_with(executable).await.unwrap().windows[0].remaining_percent,
            68
        );
    }
}
