use std::borrow::Cow;
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use openaction::Instance;
use serde::Serialize;

use super::{CachedAccount, Refresh};
use crate::app_server::AppServerError;
use crate::providers::{Provider, ProviderError};
use crate::render::{Freshness, TileImage, TileView};
use crate::usage::LimitWindow;

pub(super) struct TilePresentation {
    pub(super) view: TileView,
    status: InspectorStatus,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct InspectorStatus {
    provider: Provider,
    event: &'static str,
    state: &'static str,
    message: Cow<'static, str>,
    refreshed_at: Option<u64>,
}

#[derive(Serialize)]
pub(super) struct InspectorPayload<'a> {
    #[serde(flatten)]
    status: &'a InspectorStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    windows: Option<&'a [LimitWindow]>,
}

impl TilePresentation {
    pub(super) fn payload(&self) -> InspectorPayload<'_> {
        InspectorPayload {
            status: &self.status,
            windows: match &self.view {
                TileView::Limits { snapshot, .. } => Some(&snapshot.windows),
                _ => None,
            },
        }
    }

    fn new(
        provider: Provider,
        view: TileView,
        state: &'static str,
        message: impl Into<Cow<'static, str>>,
        refreshed_at: Option<u64>,
    ) -> Self {
        Self {
            view,
            status: InspectorStatus {
                provider,
                event: "status",
                state,
                message: message.into(),
                refreshed_at,
            },
        }
    }

    pub(super) fn error(provider: Provider, label: &Arc<str>, error: &ProviderError) -> Self {
        let message = match error {
            ProviderError::Codex(error) => match error {
                AppServerError::HomeNotSelected => {
                    return Self::new(
                        provider,
                        TileView::Unconfigured,
                        "unconfigured",
                        "Select a CODEX_HOME",
                        None,
                    );
                }
                AppServerError::InvalidHome(_) => "Bad home",
                AppServerError::CodexNotFound(_) => "Codex missing",
                AppServerError::NotAuthenticated => "Sign in",
                AppServerError::MethodUnavailable => "Update Codex",
                AppServerError::Timeout | AppServerError::Upstream(_) => "Offline",
                AppServerError::ProcessExited(_)
                | AppServerError::Protocol(_)
                | AppServerError::EmptyRateLimits => "Unavailable",
            },
            ProviderError::SignIn(_) => "Sign in",
            ProviderError::Unavailable(_) => "Unavailable",
            ProviderError::Offline => "Offline",
            ProviderError::RateLimited => "Try later",
        };
        Self::new(
            provider,
            TileView::Error {
                label: label.clone(),
                message,
            },
            "error",
            error.to_string(),
            None,
        )
    }

    pub(super) fn cached(label: &Arc<str>, account: &CachedAccount, provider: Provider) -> Self {
        let Some((snapshot, recorded)) = &account.reading else {
            return match &account.refresh {
                Refresh::Failed(error) => Self::error(provider, label, error),
                _ => Self::new(
                    provider,
                    TileView::Loading {
                        label: label.clone(),
                    },
                    "loading",
                    "Fetching limits",
                    None,
                ),
            };
        };
        let (freshness, state, message) = match &account.refresh {
            Refresh::Idle => (Freshness::Ready, "ready", Cow::Borrowed("Up to date")),
            Refresh::Running(_) => (Freshness::Refreshing, "refreshing", "Refreshing".into()),
            Refresh::Failed(error) => (Freshness::Stale, "stale", format!("Stale: {error}").into()),
        };
        Self::new(
            provider,
            TileView::Limits {
                label: label.clone(),
                snapshot: snapshot.clone(),
                codex_credits: provider == Provider::Codex,
                freshness,
            },
            state,
            message,
            recorded
                .duration_since(UNIX_EPOCH)
                .ok()
                .map(|age| age.as_secs()),
        )
    }

    pub(super) async fn send(
        &self,
        instance: &Instance,
        image: &mut TileImage,
        include_status: bool,
    ) {
        let id = &instance.instance_id;
        match image.render(&self.view) {
            Ok(image) => {
                if let Err(error) = instance.set_image(Some(image), None).await {
                    log::error!("Failed to update tile {id}: {error}");
                }
            }
            Err(error) => log::error!("Failed to render tile {id}: {error}"),
        }
        if include_status
            && let Err(error) = instance.send_to_property_inspector(self.payload()).await
        {
            log::debug!("Property inspector is unavailable for {id}: {error}");
        }
    }
}
