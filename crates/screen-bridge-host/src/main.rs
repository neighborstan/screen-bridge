use anyhow::{Context, Result};
use clap::Parser;
use screen_bridge_core::config::{load_host, load_host_session, StopMode};
use screen_bridge_core::logging;

mod cli;

use cli::Cli;

fn main() -> Result<()> {
    screen_bridge_core::runtime::configure_bundled_gstreamer_environment();

    let cli = Cli::parse();
    let stdin = cli.use_stdin_config()?;

    if cli.diagnose {
        let report = screen_bridge_host::diagnose(cli.config.as_deref());
        print!("{report}");
        if report.has_failures() {
            std::process::exit(1);
        }

        return Ok(());
    }

    let (config, stop_mode) = if stdin {
        load_host_session().context("не удалось загрузить настройки Host из stdin")?
    } else {
        let config_path = cli.required_config_path()?;
        let config = load_host(config_path).with_context(|| {
            format!(
                "не удалось загрузить host config `{}`",
                config_path.display()
            )
        })?;
        (config, StopMode::CtrlC)
    };

    if cli.print_vlc_url {
        let bind_ip = screen_bridge_host::resolve_bind_ip(&config)?;
        println!("{}", screen_bridge_host::build_vlc_url(&config, bind_ip));
        return Ok(());
    }

    let _logging_guard = logging::init(&config.logging).context("не удалось настроить logging")?;

    screen_bridge_host::run_with_stop_mode(config, stop_mode)
}
