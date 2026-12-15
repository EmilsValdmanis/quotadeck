mod antigravity;
mod claude;
mod command;
mod copilot;
mod cursor;
mod grok;
mod http;
mod muse;
mod opencode_go;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use crate::app_server::{AppServerClient, AppServerError};
use crate::settings::TileSettings;
use crate::usage::{LimitWindow, UsageSnapshot};

use http::request_json;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Provider {
    #[default]
    Codex,
    Antigravity,
    Claude,
    Grok,
    Muse,
    Cursor,
    Copilot,
    #[serde(rename = "opencode-go")]
    OpenCodeGo,
}

impl Provider {
    pub fn label(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Antigravity => "Gemini",
            Self::Claude => "Claude",
            Self::Grok => "Grok",
            Self::Muse => "Muse",
            Self::Cursor => "Cursor",
            Self::Copilot => "Copilot",
            Self::OpenCodeGo => "OpenCode Go",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum ProviderError {
    #[error(transparent)]
    Codex(#[from] AppServerError),
    #[error("{0}")]
    SignIn(&'static str),
    #[error("{0}")]
    Unavailable(&'static str),
    #[error("Could not reach the usage service")]
    Offline,
    #[error("The usage service is rate limiting requests. Try again later.")]
    RateLimited,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Account {
    Codex(AppServerClient),
    Local(Provider),
}

impl Account {
    pub fn from_settings(settings: &TileSettings) -> Result<Self, ProviderError> {
        Ok(match settings.provider {
            Provider::Codex => Self::Codex(AppServerClient::from_settings(settings)?),
            provider => Self::Local(provider),
        })
    }

    pub async fn fetch_limits(&self) -> Result<UsageSnapshot, ProviderError> {
        match self {
            Self::Codex(client) => Ok(client.fetch_limits().await?),
            Self::Local(provider) => match provider {
                Provider::Antigravity => antigravity::fetch().await,
                Provider::Claude => claude::fetch().await,
                Provider::Grok => grok::fetch().await,
                Provider::Muse => muse::fetch().await,
                Provider::Cursor => cursor::fetch().await,
                Provider::Copilot => copilot::fetch().await,
                Provider::OpenCodeGo => opencode_go::fetch().await,
                Provider::Codex => unreachable!("Codex accounts require a home"),
            },
        }
    }
}

fn quota_snapshot(
    windows: Vec<LimitWindow>,
    missing: ProviderError,
) -> Result<UsageSnapshot, ProviderError> {
    if windows.is_empty() {
        return Err(missing);
    }
    Ok(UsageSnapshot {
        windows,
        reset_credits: None,
    })
}

fn remaining_percent(used: f64) -> u8 {
    (100.0 - used).clamp(0.0, 100.0).round() as u8
}

fn parse_timestamp(value: &str) -> Option<i64> {
    OffsetDateTime::parse(value, &Rfc3339)
        .ok()
        .map(|t| t.unix_timestamp())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::HashSet;

    #[test]
    fn legacy_settings_and_provider_specific_cache_keys() {
        let legacy: TileSettings =
            serde_json::from_value(json!({"codexHome": "/example"})).unwrap();
        assert_eq!(legacy.provider, Provider::Codex);
        let mut keys = HashSet::new();
        for name in [
            "antigravity",
            "claude",
            "grok",
            "muse",
            "cursor",
            "copilot",
            "opencode-go",
        ] {
            let mut settings: TileSettings =
                serde_json::from_value(json!({"provider":name})).unwrap();
            let account = Account::from_settings(&settings).unwrap();
            assert!(keys.insert(account.clone()));
            assert_eq!(serde_json::to_value(&settings).unwrap()["provider"], name);
            assert_eq!(settings.effective_label(), settings.provider.label());
            settings.codex_home = "/another/codex".to_owned();
            settings.codex_executable = "unused".to_owned();
            assert_eq!(Account::from_settings(&settings).unwrap(), account);
        }
    }

    #[tokio::test]
    #[ignore = "queries the locally signed-in account selected by LIVE_PROVIDER"]
    async fn live_provider() {
        let name = std::env::var("LIVE_PROVIDER").expect("set LIVE_PROVIDER to a provider ID");
        let mut settings: TileSettings = serde_json::from_value(json!({"provider":name})).unwrap();
        if settings.provider == Provider::Codex {
            settings.codex_home = std::env::var("CODEX_HOME").unwrap_or_else(|_| "~/.codex".into());
        }
        let snapshot = Account::from_settings(&settings)
            .unwrap()
            .fetch_limits()
            .await
            .unwrap();
        assert!(
            !snapshot.windows.is_empty(),
            "account returned no quota windows"
        );
        assert!(snapshot.windows.iter().all(|w| w.remaining_percent <= 100));
        println!("{name}: {} quota windows", snapshot.windows.len());
    }
}
