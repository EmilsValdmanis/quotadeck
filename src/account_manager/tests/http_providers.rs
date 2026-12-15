use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

use serde_json::{Value, json};

use super::*;
use crate::render::TileImage;

const CHILD: &str = "LIMITS_HTTP_FIXTURE_CHILD";
const TEST_NAME: &str = "account_manager::tests::http_providers::refreshes_http_providers";

// Run the actual adapter, credential discovery and transport with an isolated
// environment. The fake curl is the only program on PATH. It records argv and
// the stdin configuration separately so tests can detect credential exposure.
const CURL: &str = r#"#!/bin/sh
set -eu
config=$(/bin/cat)
printf '%s\n' "$@" >> "$HOME/argv"
method=""
while [ "$#" -gt 0 ]; do
    if [ "$1" = "--request" ]; then method=$2; break; fi
    shift
done
printf 'method = %s\n%s\n---\n' "$method" "$config" >> "$HOME/requests"
case "$config" in
    *DashboardService/GetPlanInfo*) printf '{"isMerged":false}\n200' ;;
    *) /bin/cat "$HOME/reply" ;;
esac
"#;

#[tokio::test]
async fn refreshes_http_providers() {
    if std::env::var(CHILD).as_deref() == Ok("1") {
        exercise_tiles(Path::new(&std::env::var_os("HOME").unwrap())).await;
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let curl = dir.path().join("curl");
    fs::write(&curl, CURL).unwrap();
    fs::set_permissions(curl, fs::Permissions::from_mode(0o700)).unwrap();
    let child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", TEST_NAME, "--nocapture"])
        .env_clear()
        .env("HOME", dir.path())
        .env("PATH", dir.path())
        .env("OPENCODE_GO_API_KEY", "fixture-opencode-go")
        .env("COPILOT_GITHUB_TOKEN", "fixture-copilot")
        .env(CHILD, "1")
        .output()
        .unwrap();
    assert!(
        child.status.success(),
        "{}{}",
        String::from_utf8_lossy(&child.stdout),
        String::from_utf8_lossy(&child.stderr)
    );
    assert!(
        dir.path().join("completed").exists(),
        "isolated test must run"
    );
}

struct Case<'a> {
    provider: &'a str,
    method: &'a str,
    endpoints: &'a [&'a str],
    headers: &'a [&'a str],
    reply: Value,
    expected: &'a [u8],
}

async fn exercise_tiles(dir: &Path) {
    fs::create_dir(dir.join(".grok")).unwrap();
    fs::write(
        dir.join(".grok/auth.json"),
        json!({
            "https://auth.x.ai::b1a00492-073a-47ea-816f-4c329264a828":{
                "key":"fixture-grok","user_id":"fixture-user"
            }
        })
        .to_string(),
    )
    .unwrap();
    fs::create_dir_all(dir.join(".config/cursor")).unwrap();
    fs::write(
        dir.join(".config/cursor/auth.json"),
        r#"{"accessToken":"fixture-cursor"}"#,
    )
    .unwrap();
    let cases = [
        Case {
            provider: "grok",
            method: "GET",
            endpoints: &["https://cli-chat-proxy.grok.com/v1/billing?format=credits"],
            headers: &["X-XAI-Token-Auth: xai-grok-cli", "x-userid: fixture-user"],
            reply: json!({"config":{"creditUsagePercent":31}}),
            expected: &[69],
        },
        Case {
            provider: "cursor",
            method: "POST",
            endpoints: &[
                "https://api2.cursor.sh/aiserver.v1.DashboardService/GetCurrentPeriodUsage",
                "https://api2.cursor.sh/aiserver.v1.DashboardService/GetPlanInfo",
            ],
            headers: &[
                "Connect-Protocol-Version: 1",
                "Content-Type: application/json",
            ],
            reply: json!({"planUsage":{"autoPercentUsed":21,"apiPercentUsed":90,"totalPercentUsed":38}}),
            expected: &[79, 10, 62],
        },
        Case {
            provider: "opencode-go",
            method: "GET",
            endpoints: &["https://opencode.ai/inference/go/v1/usage"],
            headers: &[],
            reply: json!({"usage":{"rolling":{"percent":29}}}),
            expected: &[71],
        },
        Case {
            provider: "copilot",
            method: "GET",
            endpoints: &["https://api.github.com/copilot_internal/user"],
            headers: &[
                "Accept: application/vnd.github+json",
                "X-GitHub-Api-Version: 2022-11-28",
            ],
            reply: json!({"quota_snapshots":{"premium_interactions":{"percent_remaining":37.6,"token_based_billing":true},"chat":{"unlimited":true}}}),
            expected: &[38],
        },
    ];
    let manager = Arc::new(AccountManager::default());
    for case in cases {
        fs::write(dir.join("requests"), "").unwrap();
        fs::write(dir.join("reply"), format!("{}\n200", case.reply)).unwrap();
        let settings = serde_json::from_value(json!({"provider":case.provider})).unwrap();
        manager.subscribe("key".into(), &settings).await;
        force_refresh(&manager, "key").await.unwrap();
        let rendered = tile(&manager, "key").await;
        let status = serde_json::to_value(rendered.payload()).unwrap();
        assert_eq!(status["state"], "ready");
        assert_eq!(status["provider"], case.provider);
        let TileView::Limits {
            snapshot,
            codex_credits: false,
            ..
        } = &rendered.view
        else {
            panic!("expected provider quota on the key");
        };
        assert_eq!(
            snapshot
                .windows
                .iter()
                .map(|w| w.remaining_percent)
                .collect::<Vec<_>>(),
            case.expected
        );
        assert!(
            TileImage::default()
                .render(&rendered.view)
                .unwrap()
                .starts_with("data:image/png;base64,iVBOR")
        );
        let requests = fs::read_to_string(dir.join("requests")).unwrap();
        let mut endpoints = Vec::new();
        for config in requests
            .trim_end()
            .trim_end_matches("---")
            .trim()
            .split("\n---\n")
        {
            assert!(
                config
                    .lines()
                    .any(|line| line == format!("method = {}", case.method))
            );
            assert!(config.lines().any(|line| line
                == format!(
                    r#"header = "Authorization: Bearer fixture-{}""#,
                    case.provider
                )));
            for header in case.headers {
                assert!(
                    config
                        .lines()
                        .any(|line| line == format!(r#"header = "{header}""#))
                );
            }
            assert_eq!(config.contains(r#"data-raw = "{}""#), case.method == "POST");
            endpoints.extend(
                config
                    .lines()
                    .filter_map(|line| line.strip_prefix("url = "))
                    .map(|url| url.trim_matches('"')),
            );
        }
        assert_eq!(endpoints, case.endpoints);
        for code in [401, 429] {
            fs::write(dir.join("reply"), format!("private upstream body\n{code}")).unwrap();
            let error = force_refresh(&manager, "key").await.unwrap_err();
            if code == 401 {
                assert!(matches!(error, ProviderError::SignIn(_)));
            } else {
                assert_eq!(error, ProviderError::RateLimited);
            }
            let stale = tile(&manager, "key").await;
            let status = serde_json::to_value(stale.payload()).unwrap();
            assert_eq!(status["state"], "stale");
            assert!(!status.to_string().contains("private upstream body"));
            assert!(matches!(
                stale.view,
                TileView::Limits {
                    freshness: Freshness::Stale,
                    ..
                }
            ));
        }
    }
    assert!(
        !fs::read_to_string(dir.join("argv"))
            .unwrap()
            .contains("fixture-")
    );
    fs::write(dir.join("completed"), "").unwrap();
}
