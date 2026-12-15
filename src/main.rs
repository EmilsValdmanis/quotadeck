mod account_manager;
mod action;
mod app_server;
mod discovery;
mod providers;
mod render;
mod settings;
mod usage;

use openaction::{OpenActionResult, register_action, run};
use simplelog::{ColorChoice, Config, LevelFilter, TermLogger, TerminalMode};

use crate::account_manager::AccountManager;
use crate::action::QuotaDeckAction;

// Quota reads mostly wait on child processes, even on high-core-count hosts.
#[tokio::main(worker_threads = 2)]
async fn main() -> OpenActionResult<()> {
    if let Err(error) = TermLogger::init(
        LevelFilter::Info,
        Config::default(),
        TerminalMode::Stderr,
        ColorChoice::Never,
    ) {
        eprintln!("Logger initialization failed: {error}");
    }

    let manager = AccountManager::start();
    register_action(QuotaDeckAction::new(manager)).await;

    run(std::env::args().collect()).await
}
