use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use tokio::process::Command;

use super::command::output;
use super::{ProviderError, request_json};
use crate::usage::{LimitWindow, UsageSnapshot};

const PERIOD: &str = "https://api2.cursor.sh/aiserver.v1.DashboardService/GetCurrentPeriodUsage";
const PLAN: &str = "https://api2.cursor.sh/aiserver.v1.DashboardService/GetPlanInfo";
const SIGN_IN: ProviderError = ProviderError::SignIn("Sign in to Cursor Agent with agent login");

pub(super) async fn fetch() -> Result<UsageSnapshot, ProviderError> {
    let token = if let Some(token) = std::env::var("CURSOR_AUTH_TOKEN")
        .ok()
        .filter(|s| !s.trim().is_empty())
    {
        token
    } else {
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|p| !p.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|p| PathBuf::from(p).join(".config")))
            .ok_or(SIGN_IN)?;
        access_token(&config).await?
    };
    let bearer = format!("Bearer {}", token.trim());
    let headers = [
        ("Authorization", bearer.as_str()),
        ("Connect-Protocol-Version", "1"),
        ("x-cursor-client-type", "cli"),
    ];
    let request = json!({});
    let usage = request_json("POST", PERIOD, &headers, Some(&request)).await?;
    // Merged subscriptions draw from one pool, even when Cursor also
    // returns legacy split-pool percentages on the same response.
    let plan = &usage["planUsage"];
    let merged = if plan.get("autoPercentUsed").is_some() || plan.get("apiPercentUsed").is_some() {
        request_json("POST", PLAN, &headers, Some(&request))
            .await
            .ok()
            .filter(Value::is_object)
            .map(|v| v["isMerged"] == true)
    } else {
        None
    };
    snapshot(&usage, merged)
}

async fn access_token(config: &Path) -> Result<String, ProviderError> {
    let auth_file = config.join("cursor/auth.json");
    match std::fs::read(auth_file) {
        Ok(bytes) => {
            let auth: Value = serde_json::from_slice(&bytes)
                .map_err(|_| ProviderError::Unavailable("Invalid Cursor CLI credential file"))?;
            if let Some(token) = auth["accessToken"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
            {
                return Ok(token.to_owned());
            }
            if auth["storedIn"] == "os-secret-store" {
                // Without --unlock, search leaves a locked keyring alone.
                let mut cmd = Command::new("secret-tool");
                cmd.args([
                    "search",
                    "service",
                    "cursor-credentials",
                    "account",
                    "cursor-user",
                ]);
                let result = output(cmd).await.map_err(|_| {
                    ProviderError::Unavailable("Cursor credentials require secret-tool")
                })?;
                let record = String::from_utf8_lossy(&result.stdout);
                if let Some(token) = keyring_access_token(&record) {
                    return Ok(token);
                }
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => {
            return Err(ProviderError::Unavailable(
                "Cannot read Cursor CLI credential file",
            ));
        }
    }
    let database = config.join("Cursor/User/globalStorage/state.vscdb");
    if !database.is_file() {
        return Err(SIGN_IN);
    }
    let mut cmd = Command::new("sqlite3");
    cmd.args(["-batch", "-init", "/dev/null", "-readonly"])
        .arg(database)
        .arg("SELECT value FROM ItemTable WHERE key='cursorAuth/accessToken' LIMIT 1");
    let result = output(cmd)
        .await
        .map_err(|_| ProviderError::Unavailable("Reading Cursor desktop login requires sqlite3"))?;
    if !result.status.success() {
        return Err(ProviderError::Unavailable(
            "Cannot read Cursor desktop login",
        ));
    }
    let token = std::str::from_utf8(&result.stdout)
        .map_err(|_| SIGN_IN)?
        .trim();
    if token.is_empty() || token.starts_with("cursor-safe-storage:") {
        return Err(SIGN_IN);
    }
    Ok(token.to_owned())
}

fn keyring_access_token(record: &str) -> Option<String> {
    let data = record.lines().find_map(|s| s.strip_prefix("secret = "))?;
    let auth: Value = serde_json::from_str(data).ok()?;
    auth["accessToken"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
}

fn milliseconds(value: &Value) -> Option<i64> {
    value
        .as_i64()
        .or_else(|| value.as_str()?.parse().ok())
        .filter(|&n| n > 0)
}

fn snapshot(usage: &Value, merged: Option<bool>) -> Result<UsageSnapshot, ProviderError> {
    let plan = &usage["planUsage"];
    let end = milliseconds(&usage["billingCycleEnd"]);
    let duration = milliseconds(&usage["billingCycleStart"])
        .zip(end)
        .and_then(|(start, end)| u64::try_from(end - start).ok())
        .map(|ms| ms / 60_000)
        .filter(|n| *n > 0);
    let total = plan["totalPercentUsed"].as_f64().or_else(|| {
        let limit = plan["limit"].as_f64()?;
        let left = plan["remaining"].as_f64()?;
        (limit > 0.0).then(|| (limit - left) * 100.0 / limit)
    });
    let mut windows = Vec::new();
    let mut add = |name: &str, used: f64| {
        windows.push(LimitWindow {
            name: Some(name.into()),
            remaining_percent: (100.0 - used).clamp(0.0, 100.0).round() as u8,
            duration_minutes: duration,
            resets_at: end.map(|ms| ms / 1000),
        });
    };
    // If the optional plan lookup failed, show the authoritative total if
    // possible. This still gives a reading on both split and merged plans.
    if merged == Some(false) || (merged.is_none() && total.is_none()) {
        for (key, name) in [("autoPercentUsed", "Cursor"), ("apiPercentUsed", "Other")] {
            if let Some(used) = plan[key].as_f64() {
                add(name, used);
            }
        }
    }
    if let Some(used) = total {
        add("Plan", used);
    }
    if windows.is_empty() {
        return Err(ProviderError::Unavailable("Cursor returned no plan quotas"));
    }
    Ok(UsageSnapshot {
        windows,
        reset_credits: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_only_unmerged_plans_and_reads_millisecond_strings() {
        let usage = json!({"billingCycleStart":1767225600000_i64, "billingCycleEnd":"1769904000000",
            "planUsage":{"autoPercentUsed":0,"apiPercentUsed":75.7,"totalPercentUsed":23}});
        let windows = snapshot(&usage, Some(false)).unwrap().windows;
        assert_eq!(windows.len(), 3);
        assert_eq!(windows[0].remaining_percent, 100);
        assert_eq!(windows[1].remaining_percent, 24);
        assert_eq!(windows[2].name.as_deref(), Some("Plan"));
        assert_eq!(windows[0].resets_at, Some(1769904000));
        assert_eq!(windows[0].duration_minutes, Some(31 * 1440));
        for merged in [Some(true), None] {
            let windows = snapshot(&usage, merged).unwrap().windows;
            assert_eq!(windows.len(), 1);
            assert_eq!(windows[0].remaining_percent, 77);
        }
    }

    #[test]
    fn can_read_totals_from_a_positive_credit_limit() {
        let usage = json!({"planUsage":{"limit":5000,"remaining":4000}});
        let window = &snapshot(&usage, None).unwrap().windows[0];
        assert_eq!(window.remaining_percent, 80);
        assert_eq!(window.resets_at, None);
        assert_eq!(window.duration_minutes, None);
        for usage in [
            json!({"planUsage":{"limit":0,"remaining":0}}),
            json!({"spendLimitUsage":{"pooledLimit":500}}),
            json!({}),
        ] {
            assert!(snapshot(&usage, None).is_err());
        }
    }

    #[tokio::test]
    async fn uses_current_cli_credentials_and_detects_missing_or_invalid_files() {
        let dir = tempfile::tempdir().unwrap();
        assert!(matches!(
            access_token(dir.path()).await,
            Err(ProviderError::SignIn(_))
        ));
        std::fs::create_dir(dir.path().join("cursor")).unwrap();
        let file = dir.path().join("cursor/auth.json");
        std::fs::write(
            &file,
            br#"{"accessToken":"fixture","refreshToken":"never-send"}"#,
        )
        .unwrap();
        assert_eq!(access_token(dir.path()).await.unwrap(), "fixture");
        std::fs::write(file, b"invalid").unwrap();
        assert!(matches!(
            access_token(dir.path()).await,
            Err(ProviderError::Unavailable(_))
        ));
    }

    #[test]
    fn interprets_only_the_cursor_secret_service_record() {
        assert_eq!(
            keyring_access_token("[record]\nlabel = x\nsecret = {\"accessToken\":\"sample\"}\n"),
            Some("sample".into())
        );
        assert!(keyring_access_token("label = {\"accessToken\":\"wrong\"}").is_none());
        assert!(keyring_access_token("secret = {\"refreshToken\":\"wrong\"}").is_none());
    }
}
