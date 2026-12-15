mod presentation;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use openaction::get_instance;
use tokio::sync::{Mutex, Notify, broadcast};

use crate::providers::{Account, Provider, ProviderError};
use crate::render::TileImage;
use crate::settings::TileSettings;
use crate::usage::UsageSnapshot;
use presentation::TilePresentation;

const LAYOUT_SETTLE: Duration = Duration::from_millis(75);
const POLL_RESOLUTION: Duration = Duration::from_secs(5);
// OpenDeck can restore the profile icon after a layout edit without notifying the
// action. Reassert images above its two-second persistence debounce.
const IMAGE_RECONCILE_INTERVAL: Duration = Duration::from_secs(4);

type RefreshResult = Result<(), ProviderError>;

struct Subscription {
    provider: Provider,
    label: Arc<str>,
    account: Result<Account, ProviderError>,
}

#[derive(Default)]
enum Refresh {
    #[default]
    Idle,
    Running(broadcast::Receiver<RefreshResult>),
    Failed(ProviderError),
}

#[derive(Default)]
struct CachedAccount {
    // Each visible key contributes its own polling interval.
    subscribers: HashMap<String, Duration>,
    reading: Option<(Arc<UsageSnapshot>, SystemTime)>,
    last_attempt: Option<Instant>,
    refresh: Refresh,
}

impl CachedAccount {
    fn active_request(&self) -> Option<&broadcast::Receiver<RefreshResult>> {
        match &self.refresh {
            Refresh::Running(result) if !result.is_closed() => Some(result),
            _ => None,
        }
    }

    fn is_due(&self, now: Instant) -> bool {
        if self.subscribers.is_empty() || self.active_request().is_some() {
            return false;
        }
        self.last_attempt.is_none_or(|last| {
            let elapsed = now.duration_since(last);
            self.subscribers
                .values()
                .any(|&interval| elapsed >= interval)
        })
    }
}

#[derive(Default)]
struct ManagerState {
    tiles: HashMap<String, Subscription>,
    accounts: HashMap<Account, CachedAccount>,
}

impl ManagerState {
    fn remove_tile(&mut self, id: &str) {
        if let Some(tile) = self.tiles.remove(id)
            && let Ok(account) = tile.account
        {
            self.accounts
                .get_mut(&account)
                .expect("subscribed account")
                .subscribers
                .remove(id);
        }
    }

    fn due_accounts(
        &mut self,
        now: Instant,
    ) -> impl Iterator<Item = (&Account, &mut CachedAccount)> {
        self.accounts
            .iter_mut()
            .filter(move |(_, cache)| cache.is_due(now))
    }

    fn presentation(&self, id: &str) -> Option<TilePresentation> {
        let tile = self.tiles.get(id)?;
        Some(match &tile.account {
            Ok(account) => {
                TilePresentation::cached(&tile.label, &self.accounts[account], tile.provider)
            }
            Err(error) => TilePresentation::error(tile.provider, &tile.label, error),
        })
    }
}

#[derive(Default)]
pub struct AccountManager {
    state: Mutex<ManagerState>,
    images: Mutex<HashMap<String, TileImage>>,
    layout_changed: Notify,
}

impl AccountManager {
    pub fn start() -> Arc<Self> {
        let manager = Arc::new(Self::default());
        let polling = manager.clone();
        tokio::spawn(async move {
            let mut interval = periodic(POLL_RESOLUTION);
            loop {
                interval.tick().await;
                polling.poll_due().await;
            }
        });
        let repainting = manager.clone();
        tokio::spawn(async move {
            let mut interval = periodic(IMAGE_RECONCILE_INTERVAL);
            loop {
                // A profile switch can remove every key in a single burst.
                tokio::select! {
                    _ = interval.tick() => repainting.repaint_visible().await,
                    _ = repainting.layout_changed.notified() => interval.reset_after(LAYOUT_SETTLE),
                }
            }
        });
        manager
    }

    pub async fn subscribe(self: &Arc<Self>, id: String, settings: &TileSettings) {
        let subscription = Subscription {
            provider: settings.provider,
            label: settings.effective_label().into(),
            account: Account::from_settings(settings),
        };
        let mut state = self.state.lock().await;
        state.remove_tile(&id);
        let mut started = false;
        if let Ok(account) = &subscription.account {
            let cache = state.accounts.entry(account.clone()).or_default();
            cache
                .subscribers
                .insert(id.clone(), settings.refresh_interval());
            if cache.is_due(Instant::now()) {
                self.refresh(account, cache);
                started = true;
            }
        }
        state.tiles.insert(id.clone(), subscription);
        drop(state);
        if !started {
            self.publish_tile(&id).await;
        }
    }

    pub async fn unsubscribe(&self, id: &str) {
        self.state.lock().await.remove_tile(id);
        self.images.lock().await.remove(id);
        self.layout_changed.notify_one();
    }

    pub async fn start_manual_refresh(
        self: &Arc<Self>,
        id: String,
    ) -> impl Future<Output = Option<RefreshResult>> + use<> {
        let mut state = self.state.lock().await;
        let ManagerState { tiles, accounts } = &mut *state;
        let pending = tiles.get(&id).map(|tile| {
            let account = tile.account.clone()?;
            let cache = accounts.get_mut(&account).expect("subscribed account");
            let receiver = self.refresh(&account, cache);
            Ok::<_, ProviderError>((account, receiver))
        });
        let manager = self.clone();

        async move {
            let (account, outcome) = match pending? {
                Ok((account, mut result)) => {
                    let outcome = result
                        .recv()
                        .await
                        .unwrap_or(Err(ProviderError::Unavailable(
                            "The refresh task ended unexpectedly",
                        )));
                    (Ok(account), outcome)
                }
                Err(error) => (Err(error.clone()), Err(error)),
            };
            let state = manager.state.lock().await;
            (state.tiles.get(&id)?.account == account).then_some(outcome)
        }
    }

    async fn poll_due(self: &Arc<Self>) {
        let mut state = self.state.lock().await;
        for (account, cache) in state.due_accounts(Instant::now()) {
            self.refresh(account, cache);
        }
    }

    fn refresh(
        self: &Arc<Self>,
        account: &Account,
        cache: &mut CachedAccount,
    ) -> broadcast::Receiver<RefreshResult> {
        if let Some(result) = cache.active_request() {
            return result.resubscribe();
        }
        let (sender, receiver) = broadcast::channel(1);
        cache.refresh = Refresh::Running(receiver.resubscribe());
        cache.last_attempt = Some(Instant::now());

        let manager = self.clone();
        let account = account.clone();
        tokio::spawn(async move {
            let (result, ()) =
                tokio::join!(account.fetch_limits(), manager.publish_account(&account));
            let outcome = {
                let mut state = manager.state.lock().await;
                let cache = state.accounts.get_mut(&account).expect("active account");
                match result {
                    Ok(snapshot) => {
                        cache.reading = Some((Arc::new(snapshot), SystemTime::now()));
                        cache.refresh = Refresh::Idle;
                        Ok(())
                    }
                    Err(error) => {
                        cache.refresh = Refresh::Failed(error.clone());
                        Err(error)
                    }
                }
            };
            manager.publish_account(&account).await;
            let _ = sender.send(outcome);
        });
        receiver
    }

    async fn publish_account(&self, account: &Account) {
        let ids: Vec<_> = self.state.lock().await.accounts[account]
            .subscribers
            .keys()
            .cloned()
            .collect();
        for id in ids {
            self.publish_tile(&id).await;
        }
    }

    pub async fn publish_tile(&self, id: &str) {
        self.publish(id, true).await;
    }

    async fn repaint_visible(&self) {
        let ids: Vec<_> = self.state.lock().await.tiles.keys().cloned().collect();
        for id in ids {
            self.publish(&id, false).await;
        }
    }

    async fn publish(&self, id: &str, include_status: bool) {
        // Serialize publication so an older reading cannot overwrite a new one.
        let mut images = self.images.lock().await;
        let Some(instance) = get_instance(id.to_owned()).await else {
            return;
        };
        let Some(tile) = self.state.lock().await.presentation(id) else {
            return;
        };
        let image = images.entry(id.to_owned()).or_default();
        tile.send(&instance, image, include_status).await;
    }
}

fn periodic(period: Duration) -> tokio::time::Interval {
    let mut interval = tokio::time::interval_at(tokio::time::Instant::now() + period, period);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    interval
}
