use std::ffi::OsStr;

use serde_json::Value;
use tokio::process::Command;

use super::command::{self, CommandError};
use super::{ProviderError, parse_timestamp};
use crate::usage::{LimitWindow, UsageSnapshot};

const NO_QUOTA: ProviderError =
    ProviderError::Unavailable("Antigravity returned no percentage-based quota");
const SIGN_IN: ProviderError = ProviderError::SignIn("Sign in with the Antigravity CLI (agy)");

pub(super) async fn fetch() -> Result<UsageSnapshot, ProviderError> {
    fetch_with(OsStr::new("agy")).await
}

async fn fetch_with(executable: &OsStr) -> Result<UsageSnapshot, ProviderError> {
    let mut cli = Command::new(executable);
    cli.args(["-p", "/usage", "--output-format", "json"])
        .env("BROWSER", "false")
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY");
    let result = command::output(cli).await.map_err(|error| match error {
        CommandError::NotFound => ProviderError::Unavailable("Install the Antigravity CLI (agy)"),
        CommandError::Timeout => ProviderError::Offline,
        CommandError::Failed => ProviderError::Unavailable("Could not run agy /usage"),
    })?;
    if !result.status.success() {
        let diagnostics = [result.stderr, result.stdout].concat();
        return Err(cli_error(&String::from_utf8_lossy(&diagnostics)));
    }
    let value: Value = serde_json::from_slice(&result.stdout)
        .map_err(|_| ProviderError::Unavailable("Update agy for JSON /usage support"))?;
    if value["status"].as_str().is_some_and(|s| s != "SUCCESS") {
        return Err(cli_error(value["response"].as_str().unwrap_or("")));
    }
    parse(&value)
}

fn cli_error(message: &str) -> ProviderError {
    let message = message.to_ascii_lowercase();
    if [
        "sign in",
        "sign-in",
        "login",
        "log in",
        "authenticate",
        "unauthorized",
        "oauth",
    ]
    .iter()
    .any(|term| message.contains(term))
    {
        SIGN_IN
    } else if ["network", "connection", "timeout", "deadline exceeded"]
        .iter()
        .any(|term| message.contains(term))
    {
        ProviderError::Offline
    } else {
        ProviderError::Unavailable("Could not read quota with agy /usage")
    }
}

fn parse(value: &Value) -> Result<UsageSnapshot, ProviderError> {
    let groups = value
        .pointer("/command/data/groups")
        .and_then(Value::as_array)
        .ok_or(NO_QUOTA)?;
    let mut windows = Vec::new();
    for group in groups {
        for bucket in group["buckets"].as_array().into_iter().flatten() {
            if bucket["disabled"] == true {
                continue;
            }
            let Some(fraction) = bucket["remaining_fraction"]
                .as_f64()
                .filter(|n| (0.0..=1.0).contains(n))
            else {
                continue;
            };
            let id = bucket["id"].as_str().unwrap_or("");
            let (family, period) = id.rsplit_once('-').unwrap_or((id, ""));
            let family = match family {
                "gemini" => "Gemini",
                "3p" => "Claude/GPT",
                _ => group["name"].as_str().unwrap_or(id),
            };
            let period = bucket["window"].as_str().unwrap_or(period);
            let (period, duration_minutes) = match period {
                "weekly" => ("7d", Some(10_080)),
                "5h" | "five_hour" => ("5h", Some(300)),
                "" => (bucket["name"].as_str().unwrap_or("Limit"), None),
                unknown => (unknown, None),
            };
            windows.push(LimitWindow {
                name: Some(format!("{period} {family}").trim().to_owned()),
                remaining_percent: (fraction * 100.0).round() as u8,
                duration_minutes,
                resets_at: bucket["reset_time"].as_str().and_then(parse_timestamp),
            });
        }
    }
    if windows.is_empty() {
        return Err(NO_QUOTA);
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
    #[tokio::test]
    async fn queries_only_the_usage_command_and_keeps_each_groups_windows() {
        let executable = OsStr::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/fake-agy.sh"
        ));
        let windows = fetch_with(executable).await.unwrap().windows;
        assert_eq!(windows.len(), 3);
        assert_eq!(windows[0].remaining_percent, 88);
        assert_eq!(windows[0].duration_minutes, Some(300));
        assert_eq!(windows[0].resets_at, Some(1767225600));
        assert_eq!(windows[1].remaining_percent, 0);
        assert_eq!(windows[1].label(), "7d Gemini");
        assert_eq!(windows[2].label(), "7d Claude/GPT");
    }

    #[test]
    fn ignores_disabled_or_unmeasurable_buckets_without_inventing_limits() {
        let invalid = json!({"command":{"data":{"groups":[{"buckets":[
            {"remaining_amount":200}, {"remaining_fraction":-1}, {"remaining_fraction":1,"disabled":true}
        ]}]}}});
        assert_eq!(parse(&invalid), Err(NO_QUOTA));
        assert_eq!(parse(&json!({"usage":{"total_tokens":100}})), Err(NO_QUOTA));
        assert_eq!(cli_error("Please sign in"), SIGN_IN);
        assert_eq!(cli_error("connection refused"), ProviderError::Offline);
    }
}
