use std::{
    env, fs,
    path::{Path, PathBuf},
};

use serde_json::Value;
use tokio::process::Command;

use super::command::{CommandError, output};
use super::{ProviderError, parse_timestamp, request_json};
use crate::usage::{LimitWindow, UsageSnapshot};

const SIGN_IN: ProviderError =
    ProviderError::SignIn("Sign in to OpenCode Console or set OPENCODE_GO_API_KEY");
const NO_PLAN: ProviderError =
    ProviderError::Unavailable("This OpenCode workspace has no Go allowance");
const INVALID: ProviderError =
    ProviderError::Unavailable("OpenCode returned invalid Go usage data");
const USAGE_URL: &str = "https://opencode.ai/inference/go/v1/usage";

pub(super) async fn fetch() -> Result<UsageSnapshot, ProviderError> {
    for name in ["OPENCODE_GO_API_KEY", "OPENCODE_API_KEY"] {
        if let Ok(key) = env::var(name)
            && !key.trim().is_empty()
        {
            return fetch_key(key.trim()).await;
        }
    }

    if let Ok(content) = env::var("OPENCODE_AUTH_CONTENT") {
        let auth = serde_json::from_str(&content).map_err(|_| SIGN_IN)?;
        return fetch_key(legacy_key(&auth).ok_or(SIGN_IN)?).await;
    }
    let directory = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::home_dir().map(|p| p.join(".local/share")))
        .map(|p| p.join("opencode"));
    // OpenCode 2 owns its credential store and selects the current workspace.
    // OpenCode 1 lacks the api command and stores provider keys in auth.json.
    let binary = Path::new("opencode");
    let mut version = Command::new(binary);
    version.arg("--version");
    match output(version).await {
        Ok(result) if result.status.success() => {
            let text = String::from_utf8_lossy(&result.stdout);
            let major = text
                .trim()
                .split('.')
                .next()
                .and_then(|v| v.parse::<u32>().ok());
            if major.is_some_and(|v| v >= 2) {
                let console = fetch_cli(binary).await;
                if matches!(console, Err(ProviderError::SignIn(_)) | Err(NO_PLAN)) {
                    // Users can connect a Go key directly in /connect without signing in to Console.
                    let database = PathBuf::from(
                        env::var_os("OPENCODE_DB").unwrap_or_else(|| "opencode.db".into()),
                    );
                    let database = directory
                        .as_ref()
                        .map(|d| d.join(&database))
                        .unwrap_or(database);
                    if database.is_absolute()
                        && database.is_file()
                        && let Some(key) = stored_go_key(&database).await?
                    {
                        return fetch_key(&key).await;
                    }
                }
                return console;
            }
        }
        Ok(_) | Err(CommandError::NotFound) => (),
        Err(_) => return Err(ProviderError::Unavailable("Could not run OpenCode")),
    }

    let credentials = fs::read(directory.ok_or(SIGN_IN)?.join("auth.json")).map_err(|_| SIGN_IN)?;
    let auth = serde_json::from_slice(&credentials).map_err(|_| SIGN_IN)?;
    fetch_key(legacy_key(&auth).ok_or(SIGN_IN)?).await
}

async fn stored_go_key(database: &Path) -> Result<Option<String>, ProviderError> {
    let mut command = Command::new("sqlite3");
    command.args(["-batch", "-init", "/dev/null", "-readonly"]).arg(database)
        .arg("SELECT value FROM credential WHERE integration_id = 'opencode-go' AND active = 1 LIMIT 1");
    let result = output(command).await.map_err(|_| {
        ProviderError::Unavailable("Reading an OpenCode Go key from its database requires sqlite3")
    })?;
    if !result.status.success() {
        return Err(ProviderError::Unavailable(
            "Cannot read the OpenCode credential database",
        ));
    }
    if result.stdout.iter().all(u8::is_ascii_whitespace) {
        return Ok(None);
    }
    let row: Value = serde_json::from_slice(&result.stdout)
        .map_err(|_| ProviderError::Unavailable("Invalid OpenCode credential record"))?;
    Ok(hosted_key(&row, "key").map(str::to_owned))
}

fn hosted_key<'a>(row: &'a Value, kind: &str) -> Option<&'a str> {
    if row["type"] != kind
        || row
            .pointer("/metadata/server")
            .is_some_and(|v| !v.is_null())
    {
        return None;
    }
    row["key"].as_str().map(str::trim).filter(|v| !v.is_empty())
}

fn legacy_key(auth: &Value) -> Option<&str> {
    ["opencode-go", "opencode"]
        .into_iter()
        .find_map(|provider| hosted_key(&auth[provider], "api"))
}

async fn fetch_key(key: &str) -> Result<UsageSnapshot, ProviderError> {
    let bearer = format!("Bearer {key}");
    let response = request_json("GET", USAGE_URL, &[("Authorization", &bearer)], None).await?;
    normalize(&response["usage"])
}

async fn fetch_cli(binary: &Path) -> Result<UsageSnapshot, ProviderError> {
    let mut command = Command::new(binary);
    command.args(["api", "get", "/api/experimental/usage/limits"]);
    let response = output(command).await.map_err(|_| ProviderError::Offline)?;
    if !response.status.success() {
        return Err(ProviderError::Unavailable(
            "Could not read usage from the OpenCode service",
        ));
    }
    let body: Value = serde_json::from_slice(&response.stdout).map_err(|_| INVALID)?;
    if body.is_null() {
        return Err(SIGN_IN);
    }
    if body["go"].is_null() && body["workspace"].is_object() {
        return Err(NO_PLAN);
    }
    normalize(&body["go"])
}

fn normalize(meters: &Value) -> Result<UsageSnapshot, ProviderError> {
    let mut windows = Vec::new();
    for (field, minutes) in [
        ("rolling", Some(300)),
        ("weekly", Some(10_080)),
        ("monthly", None),
    ] {
        let meter = &meters[field];
        if meter.is_null() {
            continue;
        }
        let limited = meter["status"] == "rate-limited" || meter["limited"] == true;
        let remaining = if limited {
            0
        } else {
            let percent = meter["percent"]
                .as_f64()
                .filter(|v| (0.0..=100.0).contains(v))
                .ok_or(INVALID)?;
            (100.0 - percent).round() as u8
        };
        // CLI timestamps are milliseconds; the hosted API uses RFC 3339.
        let reset = &meter["resetsAt"];
        windows.push(LimitWindow {
            name: (field == "monthly").then(|| "Monthly".to_string()),
            remaining_percent: remaining,
            duration_minutes: minutes,
            resets_at: reset
                .as_str()
                .and_then(parse_timestamp)
                .or_else(|| reset.as_i64().map(|ms| ms / 1_000)),
        });
    }
    if windows.is_empty() {
        return Err(INVALID);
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
    fn reads_all_hosted_usage_meters_and_rate_limited_status() {
        let values = normalize(&json!({
            "rolling":{"status":"ok","percent":0,"resetsAt":"2026-11-21T15:00:00.000Z"},
            "weekly":{"status":"rate-limited","percent":99,"resetsAt":"2026-11-23T00:00:00.000Z"},
            "monthly":{"status":"ok","percent":51,"resetsAt":"2026-12-01T00:00:00.000Z"}
        }))
        .unwrap()
        .windows;
        assert_eq!(
            values
                .iter()
                .map(|w| w.remaining_percent)
                .collect::<Vec<_>>(),
            [100, 0, 49]
        );
        assert_eq!(values[2].name.as_deref(), Some("Monthly"));
        assert_eq!(values[2].resets_at, Some(1_796_083_200));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn queries_the_current_workspace_using_the_opencode_2_cli() {
        let executable = Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/fake-opencode-go.sh"
        ));
        let window = &fetch_cli(executable).await.unwrap().windows[0];
        assert_eq!(window.resets_at, Some(1_796_000_000));
        assert_eq!(window.remaining_percent, 40);
    }

    #[tokio::test]
    async fn database_reads_only_the_active_go_key() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("opencode.db");
        let setup = r#"CREATE TABLE credential (integration_id TEXT, active INTEGER, value TEXT);
            INSERT INTO credential VALUES ('opencode-go',0,'{"type":"key","key":"old"}'),
            ('other',1,'{"type":"key","key":"other"}'),
            ('opencode-go',1,'{"type":"key","key":"current"}');"#;
        let result = Command::new("sqlite3")
            .arg(&db)
            .arg(setup)
            .status()
            .await
            .unwrap();
        assert!(result.success());
        assert_eq!(
            stored_go_key(&db).await.unwrap().as_deref(),
            Some("current")
        );
    }

    #[test]
    fn reads_only_hosted_keys_preferentially_for_go() {
        let auth = json!({
            "opencode-go":{"type":"api","key":"go-key"},
            "opencode":{"type":"api","key":"console-key"}
        });
        assert_eq!(legacy_key(&auth), Some("go-key"));
        assert_eq!(
            legacy_key(
                &json!({"opencode":{"type":"api","key":"private","metadata":{"server":"https://private.example"}}})
            ),
            None
        );
        assert!(normalize(&json!({"weekly":{}})).is_err());
        assert!(normalize(&Value::Null).is_err());
    }
}
