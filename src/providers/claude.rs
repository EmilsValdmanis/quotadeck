use serde_json::Value;
use tokio::process::Command;

use super::command::{CommandError, output_with_input};
use super::{ProviderError, parse_timestamp};
use crate::usage::{LimitWindow, UsageSnapshot};

// Claude Code's SDK control protocol. Closing stdin after these two frames
// lets the CLI finish pending requests and exit without starting a model turn.
const REQUESTS: &[u8] = br#"{"type":"control_request","request_id":"init","request":{"subtype":"initialize"}}
{"type":"control_request","request_id":"quota","request":{"subtype":"get_usage","skip_behaviors":true,"detached":true}}
"#;

pub(super) async fn fetch() -> Result<UsageSnapshot, ProviderError> {
    fetch_with(Command::new("claude")).await
}

async fn fetch_with(mut command: Command) -> Result<UsageSnapshot, ProviderError> {
    command.args([
        "--print",
        "--verbose",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--no-session-persistence",
        "--safe-mode",
        "--strict-mcp-config",
        "--tools",
        "",
    ]);
    let output = output_with_input(command, REQUESTS)
        .await
        .map_err(|e| match e {
            CommandError::NotFound => ProviderError::Unavailable("Install Claude Code"),
            CommandError::Timeout => ProviderError::Offline,
            CommandError::Failed => ProviderError::Unavailable("Claude Code could not read usage"),
        })?;
    for line in output.stdout.split(|byte| *byte == b'\n') {
        let Ok(frame) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        let response = &frame["response"];
        if frame["type"] == "control_response" && response["request_id"] == "quota" {
            return if response["subtype"] == "success" {
                snapshot(&response["response"])
            } else {
                Err(ProviderError::Unavailable(
                    "Claude Code usage request failed",
                ))
            };
        }
    }
    Err(ProviderError::Unavailable(
        "Use a Claude Code version with get_usage support",
    ))
}

fn window(
    percent: &Value,
    reset: &Value,
    minutes: Option<u64>,
    name: Option<&str>,
) -> Option<LimitWindow> {
    Some(LimitWindow {
        remaining_percent: (100.0 - percent.as_f64()?).clamp(0.0, 100.0).round() as u8,
        resets_at: reset
            .as_str()
            .and_then(parse_timestamp)
            .or_else(|| reset.as_i64()),
        duration_minutes: minutes,
        name: name.map(str::to_owned),
    })
}

fn snapshot(response: &Value) -> Result<UsageSnapshot, ProviderError> {
    let limits = &response["rate_limits"];
    if response["rate_limits_available"] == false && response["subscription_type"].is_null() {
        return Err(ProviderError::SignIn(
            "Sign in to a Claude Code subscription",
        ));
    }
    if limits.is_null() {
        return Err(ProviderError::Unavailable(
            "Claude Code did not return plan usage",
        ));
    }

    let mut windows = Vec::new();
    if let Some(rows) = limits["limits"].as_array() {
        for row in rows {
            let kind = row["kind"].as_str().unwrap_or_default();
            let minutes = match kind {
                "session" => Some(300),
                "weekly_all" | "weekly_scoped" => Some(10_080),
                _ => None,
            };
            let name = row
                .pointer("/scope/model/display_name")
                .or_else(|| row.pointer("/scope/surface/display_name"))
                .and_then(Value::as_str)
                .or_else(|| {
                    minutes
                        .is_none()
                        .then_some(kind)
                        .filter(|name| !name.is_empty())
                });
            windows.extend(window(&row["percent"], &row["resets_at"], minutes, name));
        }
    }
    if windows.is_empty() {
        for (key, minutes, name) in [
            ("five_hour", 300, None),
            ("seven_day", 10_080, None),
            ("seven_day_opus", 10_080, Some("Opus")),
            ("seven_day_sonnet", 10_080, Some("Sonnet")),
            ("seven_day_oauth_apps", 10_080, Some("Apps")),
        ] {
            let row = &limits[key];
            windows.extend(window(
                &row["utilization"],
                &row["resets_at"],
                Some(minutes),
                name,
            ));
        }
    }
    if windows.is_empty() {
        return Err(ProviderError::Unavailable(
            "Claude Code returned no quota windows",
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
    fn native_rows_keep_server_order_scopes_and_durations() {
        let usage = json!({"rate_limits":{"limits":[
            {"kind":"session","percent":24.6,"resets_at":"2026-01-01T00:00:00Z"},
            {"kind":"weekly_scoped","scope":{"model":{"display_name":"Opus"}},"percent":0,"resets_at":null},
            {"kind":"new_meter","percent":100}
        ],"five_hour":{"utilization":3}}});
        let windows = snapshot(&usage).unwrap().windows;
        assert_eq!(windows.len(), 3);
        assert_eq!(windows[0].remaining_percent, 75);
        assert_eq!(windows[0].resets_at, Some(1_767_225_600));
        assert_eq!(windows[0].duration_minutes, Some(300));
        assert_eq!(windows[1].name.as_deref(), Some("Opus"));
        assert_eq!(windows[1].duration_minutes, Some(10_080));
        assert_eq!(windows[2].duration_minutes, None);
    }

    #[test]
    fn preserves_legacy_percent_units_and_missing_resets() {
        let value = json!({"rate_limits":{"limits":null,
            "five_hour":{"utilization":0.8}, "seven_day":{"utilization":150},
            "seven_day_opus":null,"extra_usage":{"utilization":40}}});
        let windows = snapshot(&value).unwrap().windows;
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0].remaining_percent, 99);
        assert_eq!(windows[0].resets_at, None);
        assert_eq!(windows[1].remaining_percent, 0);
    }

    #[test]
    fn distinguishes_no_subscription_from_unavailable_usage() {
        assert!(matches!(
            snapshot(&json!({"rate_limits_available":false,"subscription_type":null})),
            Err(ProviderError::SignIn(_))
        ));
        for limits in [
            Value::Null,
            json!({}),
            json!({"five_hour":{"utilization":null}}),
        ] {
            assert!(matches!(
                snapshot(&json!({"rate_limits_available":true,"rate_limits":limits})),
                Err(ProviderError::Unavailable(_))
            ));
        }
    }

    #[tokio::test]
    async fn queries_only_usage_with_the_cli_control_protocol() {
        let mut command = Command::new("sh");
        command.args(["-c", r#"
            read -r init && read -r usage || exit 1
            case "$init" in *'"subtype":"initialize"'*) ;; *) exit 2 ;; esac
            case "$usage" in *'"subtype":"get_usage"'*) ;; *) exit 3 ;; esac
            read -r extra && exit 4
            echo '{"type":"control_response","response":{"request_id":"init","subtype":"success"}}'
            echo '{"type":"control_response","response":{"request_id":"quota","subtype":"success","response":{"rate_limits":{"five_hour":{"utilization":9}}}}}'
        "#, "fake-claude"]);
        let windows = fetch_with(command).await.unwrap().windows;
        assert_eq!(windows[0].remaining_percent, 91);
    }
}
