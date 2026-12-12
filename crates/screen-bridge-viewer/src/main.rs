use anyhow::{Context, Result};
use clap::Parser;
use screen_bridge_core::config::{load_viewer, load_viewer_session, StopMode};
use screen_bridge_core::logging;

mod cli;

use cli::Cli;

fn main() -> Result<()> {
    screen_bridge_core::runtime::configure_bundled_gstreamer_environment();

    let cli = Cli::parse();
    if cli.diagnose {
        let report = screen_bridge_viewer::diagnose(cli.config.as_deref());
        println!("{report}");
        if report.has_errors() {
            std::process::exit(1);
        }
        return Ok(());
    }

    let path = cli.config.context("укажите --config <PATH>")?;
    let (config, stop_mode) = if path.as_os_str() == "-" {
        load_viewer_session().context("не удалось загрузить настройки Viewer из stdin")?
    } else {
        let config = load_viewer(&path)
            .with_context(|| format!("не удалось загрузить viewer config `{}`", path.display()))?;
        (config, StopMode::CtrlC)
    };

    let _logging_guard = logging::init(&config.logging).context("не удалось настроить logging")?;

    screen_bridge_viewer::run_with_stop_mode(config, stop_mode)
}
