use std::{env, fs, path::PathBuf};

use serde_json::Value;

use super::{ProviderError, parse_timestamp, request_json};
use crate::usage::{LimitWindow, UsageSnapshot};

const CREDITS_URL: &str = "https://cli-chat-proxy.grok.com/v1/billing?format=credits";
const GROK_SCOPE: &str = "https://auth.x.ai::b1a00492-073a-47ea-816f-4c329264a828";
const SIGN_IN: ProviderError =
    ProviderError::SignIn("Open Grok to refresh your sign-in, or run grok login");
const NO_QUOTA: ProviderError =
    ProviderError::Unavailable("Grok did not report included credit usage");

pub(super) async fn fetch() -> Result<UsageSnapshot, ProviderError> {
    let directory = env::var_os("GROK_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::home_dir().map(|path| path.join(".grok")))
        .ok_or(SIGN_IN)?;
    let bytes = fs::read(directory.join("auth.json")).map_err(|_| SIGN_IN)?;
    let auth: Value = serde_json::from_slice(&bytes).map_err(|_| SIGN_IN)?;
    let (key, user) = credential(&auth).ok_or(SIGN_IN)?;
    let bearer = format!("Bearer {key}");
    let headers = [
        ("Authorization", bearer.as_str()),
        ("X-XAI-Token-Auth", "xai-grok-cli"),
        ("x-userid", user),
    ];
    let credits = request_json("GET", CREDITS_URL, &headers, None)
        .await
        .map_err(|error| match error {
            ProviderError::SignIn(_) => SIGN_IN,
            other => other,
        })?;
    let config = &credits["config"];
    let monthly = if config["isUnifiedBillingUser"] == true
        && config["currentPeriod"]["type"] != "USAGE_PERIOD_TYPE_MONTHLY"
    {
        // Unified billing can report a separate monthly cap alongside the weekly pool.
        let result = request_json(
            "GET",
            "https://cli-chat-proxy.grok.com/v1/billing",
            &headers,
            None,
        )
        .await;
        match result {
            Ok(data) => Some(data),
            Err(_) if config["creditUsagePercent"].is_number() => None,
            Err(error) => return Err(error),
        }
    } else {
        None
    };
    normalize(
        &credits,
        monthly.as_ref(),
        time::OffsetDateTime::now_utc().unix_timestamp(),
    )
}

// auth.json is keyed by issuer and client ID. Credentials for enterprise issuers
// and other kinds of accounts must never be forwarded to the public billing API.
fn credential(auth: &Value) -> Option<(&str, &str)> {
    let login = auth.get(GROK_SCOPE)?;
    let token = login["key"].as_str()?.trim();
    let user = login["user_id"].as_str()?.trim();
    (!token.is_empty() && !user.is_empty()).then_some((token, user))
}

fn cents(value: &Value) -> Option<f64> {
    let amount = value.as_object()?;
    match amount.get("val") {
        None => Some(0.0), // Protobuf JSON omits a zero-valued scalar.
        Some(v) => v
            .as_f64()
            .or_else(|| v.as_str()?.parse::<i64>().ok().map(|n| n as f64)),
    }
}

fn monthly_usage(config: &Value) -> Option<f64> {
    let limit = cents(&config["monthlyLimit"])?;
    if limit <= 0.0 {
        return None;
    }
    Some(cents(&config["used"])? * 100.0 / limit)
}

fn normalize(
    credits: &Value,
    monthly: Option<&Value>,
    now: i64,
) -> Result<UsageSnapshot, ProviderError> {
    let config = &credits["config"];
    let extra = monthly.map(|v| &v["config"]);
    let mut windows = Vec::new();
    let mut used = config["creditUsagePercent"]
        .as_f64()
        .or_else(|| monthly_usage(config));
    // The protobuf service omits zero percentages. Confirm a current allowance
    // before defaulting an omitted scalar; unified accounts may instead be
    // metered exclusively by the monthly response.
    if used.is_none()
        && config.get("creditUsagePercent").is_none()
        && (config["isUnifiedBillingUser"] != true
            || extra.and_then(|m| cents(&m["monthlyLimit"])) == Some(0.0))
        && config["currentPeriod"]["end"]
            .as_str()
            .and_then(parse_timestamp)
            .is_some_and(|end| end > now)
    {
        used = Some(0.0);
    }
    if let Some(used) = used {
        windows.push(window(config, used));
    }
    if let Some(config) = extra
        && let Some(used) = monthly_usage(config)
    {
        windows.push(window(config, used));
    }
    if windows.is_empty() {
        return Err(NO_QUOTA);
    }
    Ok(UsageSnapshot {
        windows,
        reset_credits: None,
    })
}

fn window(config: &Value, used: f64) -> LimitWindow {
    let period = &config["currentPeriod"];
    let reset = period["end"]
        .as_str()
        .or_else(|| config["billingPeriodEnd"].as_str())
        .and_then(parse_timestamp);
    let start = period["start"]
        .as_str()
        .or_else(|| config["billingPeriodStart"].as_str())
        .and_then(parse_timestamp);
    let duration = start
        .zip(reset)
        .and_then(|(a, b)| b.checked_sub(a))
        .and_then(|seconds| u64::try_from(seconds / 60).ok())
        .filter(|&m| m > 0);
    let name = match period["type"].as_str() {
        Some("USAGE_PERIOD_TYPE_WEEKLY") => "Weekly",
        Some("USAGE_PERIOD_TYPE_MONTHLY") => "Monthly",
        _ if !config["monthlyLimit"].is_null() => "Monthly",
        _ => "Credits",
    };
    LimitWindow {
        name: Some(name.to_string()),
        remaining_percent: (100.0 - used).clamp(0.0, 100.0).round() as u8,
        duration_minutes: duration,
        resets_at: reset,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn prefers_credits_percentage_and_current_period() {
        let value = json!({"config":{
            "creditUsagePercent":12.8,"monthlyLimit":{"val":100},"used":{"val":75},
            "currentPeriod":{"type":"USAGE_PERIOD_TYPE_WEEKLY","start":"2026-06-01T00:00:00Z","end":"2026-06-08T00:00:00Z"}
        }});
        let window = &normalize(&value, None, 0).unwrap().windows[0];
        assert_eq!(window.remaining_percent, 87);
        assert_eq!(window.duration_minutes, Some(10_080));
        assert_eq!(window.resets_at, Some(1_780_876_800));
        assert_eq!(window.name.as_deref(), Some("Weekly"));
    }

    #[test]
    fn reads_legacy_cents_and_preserves_known_zero_without_inventing_missing_usage() {
        for (used, expected) in [
            (json!({"val":"160"}), 20),
            (json!({}), 100),
            (json!({"val":240}), 0),
        ] {
            let config = json!({"monthlyLimit":{"val":"200"}, "used":used});
            assert_eq!(
                normalize(&json!({"config":config}), None, 0)
                    .unwrap()
                    .windows[0]
                    .remaining_percent,
                expected
            );
        }
        assert!(normalize(&json!({"config":{"monthlyLimit":{"val":200}}}), None, 0).is_err());
        assert!(normalize(&json!({"config":{"monthlyLimit":{},"used":{}}}), None, 0).is_err());
        assert!(normalize(&json!({"config":{"prepaidBalance":{"val":500}}}), None, 0).is_err());
    }

    #[test]
    fn unified_accounts_can_have_two_allowances_or_only_a_monthly_one() {
        let mut credits = json!({"config":{"isUnifiedBillingUser":true,"creditUsagePercent":20,
            "currentPeriod":{"type":"USAGE_PERIOD_TYPE_WEEKLY","end":"2026-06-08T00:00:00Z"}}});
        let monthly = json!({"config":{"monthlyLimit":{"val":400},"used":{"val":200}}});
        let result = normalize(&credits, Some(&monthly), 0).unwrap();
        assert_eq!(
            result
                .windows
                .iter()
                .map(|w| w.remaining_percent)
                .collect::<Vec<_>>(),
            [80, 50]
        );
        credits["config"]
            .as_object_mut()
            .unwrap()
            .remove("creditUsagePercent");
        let result = normalize(&credits, Some(&monthly), 0).unwrap();
        assert_eq!(result.windows.len(), 1);
        assert_eq!(result.windows[0].name.as_deref(), Some("Monthly"));
        let zero = json!({"config":{"monthlyLimit":{}}});
        assert_eq!(
            normalize(&credits, Some(&zero), 0).unwrap().windows[0].remaining_percent,
            100
        );
        assert!(normalize(&credits, Some(&zero), i64::MAX).is_err());
    }

    #[test]
    fn selects_only_the_grok_cli_login() {
        let mut auth = json!({"https://custom.example::id":{"key":"other","user_id":"x"}});
        assert!(credential(&auth).is_none());
        auth[GROK_SCOPE] = json!({"key":"test-token","user_id":"test-user"});
        assert_eq!(credential(&auth), Some(("test-token", "test-user")));
    }
}
