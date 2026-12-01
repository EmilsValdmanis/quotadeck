use std::{env, fs, path::PathBuf};

use serde_json::Value;
use tokio::process::Command;

use super::{ProviderError, command, parse_timestamp, request_json};
use crate::usage::{LimitWindow, UsageSnapshot};

const ENDPOINT: &str = "https://api.github.com/copilot_internal/user";
const SIGN_IN: ProviderError =
    ProviderError::SignIn("Sign in to GitHub Copilot or use gh auth login for github.com");
const NO_QUOTA: ProviderError =
    ProviderError::Unavailable("GitHub reported no measurable Copilot quota");

pub(super) async fn fetch() -> Result<UsageSnapshot, ProviderError> {
    let token = credential().await?;
    let auth = format!("Bearer {token}");
    let response = request_json(
        "GET",
        ENDPOINT,
        &[
            ("Authorization", &auth),
            ("Accept", "application/vnd.github+json"),
            ("User-Agent", env!("CARGO_PKG_NAME")),
            ("X-GitHub-Api-Version", "2022-11-28"),
        ],
        None,
    )
    .await?;
    parse(&response)
}

async fn credential() -> Result<String, ProviderError> {
    for key in ["COPILOT_GITHUB_TOKEN", "GH_TOKEN", "GITHUB_TOKEN"] {
        if let Ok(value) = env::var(key)
            && !value.trim().is_empty()
        {
            return Ok(value.trim().to_owned());
        }
    }
    let config = env::var_os("COPILOT_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|dir| PathBuf::from(dir).join(".copilot")))
        .and_then(|dir| fs::read_to_string(dir.join("config.json")).ok())
        .and_then(|text| parse_config(&text));
    let mut gh = Command::new("gh");
    gh.args(["auth", "token", "--hostname", "github.com"]);
    if let Some(config) = config {
        let account = configured_account(&config)?;
        if let Some(login) = account {
            let key = format!("https://github.com:{login}");
            // Look up only the selected account. A keyring can hold several GitHub identities.
            let mut keyring = Command::new("secret-tool");
            keyring.args(["lookup", "service", "copilot-cli", "username", &key]);
            if let Some(token) = read_command_token(keyring).await {
                return Ok(token);
            }
            if let Some(token) = config["copilot_tokens"][&key]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                return Ok(token.to_owned());
            }
            gh.args(["--user", login]);
        }
    }
    read_command_token(gh).await.ok_or(SIGN_IN)
}

fn parse_config(text: &str) -> Option<Value> {
    // Current CLI versions prepend a pair of line comments to their managed JSON.
    let json = text
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n");
    serde_json::from_str(&json).ok()
}

fn configured_account(config: &Value) -> Result<Option<&str>, ProviderError> {
    let user = config
        .get("last_logged_in_user")
        .or_else(|| config.get("lastLoggedInUser"))
        .filter(|u| !u.is_null());
    if let Some(user) = user {
        if !matches!(
            user["host"].as_str(),
            Some("https://github.com" | "github.com")
        ) {
            return Err(ProviderError::Unavailable(
                "Copilot requires a github.com account",
            ));
        }
        return user["login"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(Some)
            .ok_or(SIGN_IN);
    }
    // Older plaintext stores can contain a token without the active-user field.
    if let Some(tokens) = config["copilot_tokens"]
        .as_object()
        .filter(|t| !t.is_empty())
    {
        if tokens.len() != 1 {
            return Err(SIGN_IN);
        }
        let key = tokens.keys().next().expect("one token");
        return key
            .strip_prefix("https://github.com:")
            .filter(|s| !s.is_empty())
            .map(Some)
            .ok_or(SIGN_IN);
    }
    Ok(None)
}

async fn read_command_token(command: Command) -> Option<String> {
    let output = command::output(command).await.ok()?;
    if !output.status.success() {
        return None;
    }
    let token = String::from_utf8(output.stdout).ok()?;
    let token = token.trim();
    (!token.is_empty()).then(|| token.to_owned())
}

fn reset_date(text: &str) -> Option<i64> {
    if text.len() == 10 {
        parse_timestamp(&format!("{text}T00:00:00Z"))
    } else {
        parse_timestamp(text)
    }
}

fn share(remaining: &Value, entitlement: &Value) -> Option<f64> {
    let total = entitlement.as_f64().filter(|n| *n > 0.0)?;
    let remaining = remaining.as_f64().filter(|n| (0.0..=total).contains(n))?;
    Some(remaining / total * 100.0)
}

fn parse(value: &Value) -> Result<UsageSnapshot, ProviderError> {
    let reset = [
        "quota_reset_date_utc",
        "quota_reset_date",
        "limited_user_reset_date",
    ]
    .into_iter()
    .find_map(|field| value[field].as_str().and_then(reset_date));
    let mut windows = Vec::new();
    for (key, label) in [
        ("premium_interactions", "Premium"),
        ("chat", "Chat"),
        ("completions", "Completions"),
    ] {
        let bucket = &value["quota_snapshots"][key];
        if bucket["unlimited"] == true
            || bucket["entitlement"]
                .as_f64()
                .is_some_and(|total| total <= 0.0)
        {
            continue;
        }
        let percentage = if bucket.is_null() {
            share(
                &value["limited_user_quotas"][key],
                &value["monthly_quotas"][key],
            )
        } else {
            bucket["percent_remaining"]
                .as_f64()
                .filter(|n| (0.0..=100.0).contains(n))
                .or_else(|| share(&bucket["quota_remaining"], &bucket["entitlement"]))
                .or_else(|| share(&bucket["remaining"], &bucket["entitlement"]))
        };
        if let Some(percentage) = percentage {
            let label = match (key, bucket["token_based_billing"].as_bool()) {
                ("chat", Some(true)) => "Chat credits",
                ("premium_interactions", Some(true)) => "Premium credits",
                _ => label,
            };
            windows.push(LimitWindow {
                name: Some(label.to_owned()),
                remaining_percent: percentage.round() as u8,
                // A calendar billing cycle has variable length. Only the reset is known.
                duration_minutes: None,
                resets_at: bucket["quota_reset_at"]
                    .as_i64()
                    .filter(|at| *at > 0)
                    .or(reset),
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

    #[test]
    fn reads_metered_credits_per_bucket_reset_and_skips_unlimited_allowances() {
        let quota = json!({"quota_reset_date_utc":"2026-01-01T04:00:00Z","quota_snapshots":{
            "premium_interactions":{"token_based_billing":true,"percent_remaining":37.6,"quota_reset_at":1234,"entitlement":100,"remaining":10},
            "chat":{"unlimited":true,"percent_remaining":100},
            "completions":{"quota_remaining":0,"entitlement":50}
        }});
        let windows = parse(&quota).unwrap().windows;
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0].label(), "Premium credits");
        assert_eq!(windows[0].remaining_percent, 38);
        assert_eq!(windows[0].resets_at, Some(1234));
        assert_eq!(windows[1].remaining_percent, 0);
        assert_eq!(windows[1].resets_at, Some(1767240000));
    }

    #[test]
    fn handles_legacy_free_plan_and_date_only_reset() {
        let quota = json!({"limited_user_reset_date":"2026-01-01","limited_user_quotas":{"chat":15,"completions":100},"monthly_quotas":{"chat":50,"completions":2000}});
        let windows = parse(&quota).unwrap().windows;
        assert_eq!(windows[0].remaining_percent, 30);
        assert_eq!(windows[1].remaining_percent, 5);
        assert_eq!(windows[1].resets_at, Some(1767225600));
    }

    #[test]
    fn refuses_undefined_or_unmeasurable_percentages() {
        assert_eq!(
            parse(
                &json!({"quota_snapshots": {"premium_interactions": {"remaining":0,"entitlement":0,"percent_remaining":100},"chat":{"percent_remaining":-1},"completions":{"unlimited":true}}})
            ),
            Err(NO_QUOTA)
        );
        assert_eq!(parse(&json!({"error":"missing"})), Err(NO_QUOTA));
    }

    #[test]
    fn selects_only_the_active_dotcom_login_and_accepts_commented_config() {
        let config = parse_config("// managed file\n{\"last_logged_in_user\":{\"host\":\"https://github.com\",\"login\":\"alice\"},\"copilot_tokens\":{\"https://github.com:bob\":\"other\"}}").unwrap();
        assert_eq!(configured_account(&config).unwrap(), Some("alice"));
        assert!(
            configured_account(
                &json!({"last_logged_in_user":{"host":"https://corp.ghe.com","login":"bob"}})
            )
            .is_err()
        );
        assert_eq!(
            configured_account(
                &json!({"copilot_tokens":{"https://github.com:alice":"a","https://github.com:bob":"b"}})
            ),
            Err(SIGN_IN)
        );
        assert_eq!(
            configured_account(&json!({"copilot_tokens":{"https://github.com:bob":"b"}})).unwrap(),
            Some("bob")
        );
        assert_eq!(configured_account(&json!({})).unwrap(), None);
    }
}
