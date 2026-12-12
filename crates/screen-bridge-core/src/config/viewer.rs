//! Viewer config schema и validation.

use std::fmt;
use std::net::Ipv4Addr;

use serde::Deserialize;

use crate::config::validate::{
    invalid, validate_access_token, validate_auth_user, validate_logging, validate_non_empty,
    validate_one_of, validate_port, validate_positive_u32, validate_stream_path,
};
use crate::config::{ConfigError, LoggingConfig};
use crate::secret::Secret;

#[derive(Debug, Clone, Deserialize, Eq, PartialEq)]
#[serde(default, deny_unknown_fields)]
/// Полный config для `screen-bridge-viewer`.
pub struct ViewerConfig {
    /// Настройки подключения к host.
    pub connection: ConnectionConfig,
    /// Настройки RTSP playback.
    pub playback: PlaybackConfig,
    /// Настройки логирования.
    pub logging: LoggingConfig,
}

impl Default for ViewerConfig {
    fn default() -> Self {
        Self {
            connection: ConnectionConfig::default(),
            playback: PlaybackConfig::default(),
            logging: LoggingConfig {
                file_prefix: "viewer".to_owned(),
                ..LoggingConfig::default()
            },
        }
    }
}

#[derive(Clone, Deserialize, Eq, PartialEq)]
#[serde(default, deny_unknown_fields)]
/// Настройки подключения viewer к host.
pub struct ConnectionConfig {
    /// IPv4 или hostname host machine.
    pub host: String,
    /// RTSP port host machine.
    pub port: u16,
    /// RTSP path, например `/screen`.
    pub stream_path: String,
    /// Имя пользователя для RTSP Basic auth.
    pub auth_user: String,
    /// Token для RTSP Basic auth.
    pub access_token: Secret,
}

impl fmt::Debug for ConnectionConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Вместо имени ПК в TOML по ошибке вставляют полный VLC URL.
        f.debug_struct("ConnectionConfig")
            .field("port", &self.port)
            .finish_non_exhaustive()
    }
}

impl Default for ConnectionConfig {
    fn default() -> Self {
        Self {
            host: "192.168.1.25".to_owned(),
            port: 8554,
            stream_path: "/screen".to_owned(),
            auth_user: "viewer".to_owned(),
            access_token: Secret::new("change-me-please-16"),
        }
    }
}

#[derive(Debug, Clone, Deserialize, Eq, PartialEq)]
#[serde(default, deny_unknown_fields)]
/// Настройки воспроизведения RTSP stream.
pub struct PlaybackConfig {
    /// Transport для RTSP. В MVP разрешен только "tcp".
    pub rtsp_transport: String,
    /// GStreamer latency buffer в миллисекундах.
    pub latency_ms: u32,
    /// Автопереподключение. В MVP должно быть `false`.
    pub reconnect: bool,
}

impl Default for PlaybackConfig {
    fn default() -> Self {
        Self {
            rtsp_transport: "tcp".to_owned(),
            latency_ms: 100,
            reconnect: false,
        }
    }
}

/// Проверяет viewer config по правилам MVP.
pub fn validate_viewer(config: ViewerConfig) -> Result<ViewerConfig, ConfigError> {
    validate_host_name(&config.connection.host)?;
    validate_port("connection.port", config.connection.port)?;
    validate_stream_path("connection.stream_path", &config.connection.stream_path)?;
    validate_auth_user("connection.auth_user", &config.connection.auth_user)?;
    validate_access_token(&config.connection.access_token)?;

    validate_one_of(
        "playback.rtsp_transport",
        &config.playback.rtsp_transport,
        &["tcp"],
    )?;
    validate_positive_u32("playback.latency_ms", config.playback.latency_ms)?;

    if config.playback.reconnect {
        return invalid(
            "playback.reconnect",
            "MVP поддерживает только reconnect = false",
        );
    }

    validate_logging(&config.logging)?;

    Ok(config)
}

fn validate_host_name(host: &str) -> Result<(), ConfigError> {
    validate_non_empty("connection.host", host)?;
    if host.parse::<Ipv4Addr>().is_ok() {
        return Ok(());
    }

    // Имя передается в DNS и в адрес RTSP. Разрешаем также локальные имена
    // Windows с подчеркиванием и полные доменные имена с точкой на конце.
    let name = host.strip_suffix('.').unwrap_or(host);
    if name.len() > 253
        || name.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        || !name.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .chars()
                    .all(|c| c.is_alphanumeric() || c == '-' || c == '_')
        })
    {
        return invalid(
            "connection.host",
            "укажите IPv4 или имя компьютера без порта, пути и данных для входа",
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{load_viewer, parse_viewer_toml};

    fn valid_viewer_config() -> ViewerConfig {
        let mut config = ViewerConfig::default();
        config.connection.access_token = Secret::new("valid-token-1234");
        config
    }

    #[test]
    fn parse_viewer_toml_should_accept_example_config() {
        // Given
        let toml = include_str!("../../../../config/viewer.example.toml");

        // When
        let result = parse_viewer_toml(toml);

        // Then
        assert!(result.is_ok());
    }

    #[test]
    fn parse_viewer_toml_should_apply_defaults() {
        // Given
        let toml = "";

        // When
        let result = parse_viewer_toml(toml).unwrap();

        // Then
        assert_eq!(result.connection.host, "192.168.1.25");
        assert_eq!(result.connection.port, 8554);
        assert_eq!(result.connection.stream_path, "/screen");
        assert_eq!(result.connection.auth_user, "viewer");
        assert_eq!(result.playback.rtsp_transport, "tcp");
        assert_eq!(result.playback.latency_ms, 100);
        assert!(!result.playback.reconnect);
        assert_eq!(result.logging.level, "info");
        assert_eq!(result.logging.file_prefix, "viewer");
    }

    #[test]
    fn load_viewer_should_reject_example_placeholder_token() {
        // Given
        let path = example_config_path("viewer.example.toml");

        // When
        let result = load_viewer(path);

        // Then
        let error = result.unwrap_err().to_string();
        assert!(error.contains("измените `access_token`"));
    }

    #[test]
    fn validate_viewer_should_accept_valid_config() {
        // Given
        let config = valid_viewer_config();

        // When
        let result = validate_viewer(config);

        // Then
        assert!(result.is_ok());
    }

    #[test]
    fn host_name_should_accept_local_names_and_reject_urls_and_partial_addresses() {
        for host in [
            "127.0.0.1",
            "localhost",
            "HOME_PC",
            "ПК-1.local.",
            "pc-lan.local",
        ] {
            assert!(validate_host_name(host).is_ok());
        }
        for host in [
            "rtsp://viewer:example-secret-1234@127.0.0.1/screen",
            "viewer%3Aexample-secret-1234%40127.0.0.1",
            "host:8554",
            "host/screen",
            "127.0.0.999",
            "127.1",
            "home..lan",
            "host\0",
        ] {
            let mut config = valid_viewer_config();
            config.connection.host = host.into();
            assert!(!format!("{config:?}").contains("example-secret"));
            let error = validate_viewer(config).unwrap_err();
            assert!(error.to_string().contains("connection.host"));
            assert!(!format!("{error} {error:?}").contains("example-secret"));
        }
    }

    #[test]
    fn validate_viewer_should_reject_invalid_connection_values() {
        assert_invalid_field(
            with_viewer_config(|config| config.connection.host.clear()),
            "connection.host",
        );
        assert_invalid_field(
            with_viewer_config(|config| config.connection.port = 0),
            "connection.port",
        );
        assert_invalid_field(
            with_viewer_config(|config| config.connection.stream_path = "screen".to_owned()),
            "connection.stream_path",
        );
        assert_invalid_field(
            with_viewer_config(|config| config.connection.auth_user.clear()),
            "connection.auth_user",
        );
    }

    #[test]
    fn validate_viewer_should_reject_invalid_token() {
        // Given
        let mut config = valid_viewer_config();
        config.connection.access_token = Secret::new("change-me-please-16");

        // When
        let result = validate_viewer(config);

        // Then
        assert!(result
            .unwrap_err()
            .to_string()
            .contains("измените `access_token`"));
    }

    #[test]
    fn validate_viewer_should_reject_invalid_playback_values() {
        assert_invalid_field(
            with_viewer_config(|config| config.playback.rtsp_transport = "udp".to_owned()),
            "playback.rtsp_transport",
        );
        assert_invalid_field(
            with_viewer_config(|config| config.playback.latency_ms = 0),
            "playback.latency_ms",
        );
        assert_invalid_field(
            with_viewer_config(|config| config.playback.reconnect = true),
            "playback.reconnect",
        );
    }

    fn with_viewer_config(
        mutate: impl FnOnce(&mut ViewerConfig),
    ) -> Result<ViewerConfig, ConfigError> {
        let mut config = valid_viewer_config();
        mutate(&mut config);
        validate_viewer(config)
    }

    fn assert_invalid_field(result: Result<ViewerConfig, ConfigError>, field: &str) {
        let error = result.unwrap_err().to_string();
        assert!(
            error.contains(field),
            "error `{error}` should contain `{field}`"
        );
    }

    fn example_config_path(file_name: &str) -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("config")
            .join(file_name)
    }
}
