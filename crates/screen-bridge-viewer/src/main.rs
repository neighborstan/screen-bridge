use anyhow::{Context, Result};
use clap::Parser;
use screen_bridge_core::config::{load_viewer, load_viewer_session, StopMode};
use screen_bridge_core::logging;

mod cli;

use cli::Cli;

fn main() -> Result<()> {
    screen_bridge_core::runtime::configure_bundled_gstreamer_environment();

    let cli = Cli::parse();
    let (config, stop_mode) = if cli.config.as_os_str() == "-" {
        load_viewer_session().context("не удалось загрузить настройки Viewer из stdin")?
    } else {
        let config = load_viewer(&cli.config).with_context(|| {
            format!(
                "не удалось загрузить viewer config `{}`",
                cli.config.display()
            )
        })?;
        (config, StopMode::CtrlC)
    };

    let _logging_guard = logging::init(&config.logging).context("не удалось настроить logging")?;

    screen_bridge_viewer::run_with_stop_mode(config, stop_mode)
}
