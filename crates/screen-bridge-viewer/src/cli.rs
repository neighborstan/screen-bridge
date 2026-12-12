use std::path::PathBuf;

use clap::Parser;

#[derive(Debug, Parser)]
#[command(name = "screen-bridge-viewer")]
#[command(version)]
#[command(about = "ScreenBridge RTSP viewer")]
pub(crate) struct Cli {
    #[arg(
        long,
        required_unless_present = "diagnose",
        value_name = "PATH",
        help = "Path to viewer TOML config or - for the portable launcher pipe"
    )]
    pub(crate) config: Option<PathBuf>,

    #[arg(
        long,
        help = "Check configuration, TCP and video components, then exit"
    )]
    pub(crate) diagnose: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_should_parse_config_flag() {
        // Given
        let args = ["screen-bridge-viewer", "--config", "config/viewer.toml"];

        // When
        let cli = Cli::try_parse_from(args).unwrap();

        // Then
        assert_eq!(cli.config.unwrap(), PathBuf::from("config/viewer.toml"));
        assert!(!cli.diagnose);
    }

    #[test]
    fn cli_should_require_config_flag() {
        // Given
        let args = ["screen-bridge-viewer"];

        // When
        let result = Cli::try_parse_from(args);

        // Then
        assert!(result.is_err());
    }

    #[test]
    fn cli_should_accept_stdin() {
        let cli = Cli::try_parse_from(["screen-bridge-viewer", "--config", "-"]).unwrap();
        assert_eq!(cli.config.unwrap().as_os_str(), "-");
    }

    #[test]
    fn cli_should_diagnose_explicit_sources_and_report_a_missing_source() {
        for source in [None, Some("viewer.toml"), Some("-")] {
            let mut args = vec!["screen-bridge-viewer", "--diagnose"];
            if let Some(path) = source {
                args.extend(["--config", path]);
            }
            let cli = Cli::try_parse_from(args).unwrap();
            assert!(cli.diagnose);
            assert_eq!(cli.config, source.map(PathBuf::from));
        }
    }
}
