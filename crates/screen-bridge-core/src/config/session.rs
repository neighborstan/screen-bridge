//! Настройки одного запуска. В режиме portable открытый stdin связывает
//! время жизни роли с окном, которое ее запустило.

use std::io::{self, BufRead};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::Duration;

use super::{
    parse_host_toml, parse_viewer_toml, validate_host, validate_viewer, ConfigError, HostConfig,
    ViewerConfig,
};

const MAX_SESSION_BYTES: usize = 64 * 1024;
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);

/// Условие остановки запущенной роли.
pub enum StopMode {
    /// Обычный запуск из консоли.
    CtrlC,
    /// Окно запуска закрыло канал или аварийно завершилось.
    Launcher(Receiver<()>),
}

/// Загружает из stdin настройки Host до обязательного разделителя NUL.
pub fn load_host_session() -> Result<(HostConfig, StopMode), ConfigError> {
    load_session(|input| validate_host(parse_host_toml(input)?))
}

/// Загружает из stdin настройки Viewer до обязательного разделителя NUL.
pub fn load_viewer_session() -> Result<(ViewerConfig, StopMode), ConfigError> {
    load_session(|input| validate_viewer(parse_viewer_toml(input)?))
}

fn load_session<T>(
    parse: impl FnOnce(&str) -> Result<T, ConfigError>,
) -> Result<(T, StopMode), ConfigError> {
    let config = read_session(io::stdin().lock(), parse)?;

    let (stop, closed) = mpsc::channel();
    thread::Builder::new()
        .name("launcher-stdin".into())
        .spawn(move || {
            // Повторная блокировка stdin сохраняет данные, прочитанные за NUL.
            // И EOF, и ошибка канала означают потерю связи с окном запуска.
            let _ = io::copy(&mut io::stdin().lock(), &mut io::sink());
            if stop.send(()).is_ok() {
                // Если родитель исчез, зависший вызов GStreamer некому прервать.
                thread::sleep(SHUTDOWN_TIMEOUT);
                if stop.send(()).is_ok() {
                    std::process::exit(1);
                }
            }
        })
        .map_err(ConfigError::Session)?;
    Ok((config, StopMode::Launcher(closed)))
}

fn read_session<T>(
    reader: impl BufRead,
    parse: impl FnOnce(&str) -> Result<T, ConfigError>,
) -> Result<T, ConfigError> {
    let mut bytes = Vec::new();
    reader
        .take((MAX_SESSION_BYTES + 1) as u64)
        .read_until(0, &mut bytes)
        .map_err(ConfigError::Session)?;
    // Потеря родителя в момент отправки не должна запускать автономный Host.
    if bytes.last() != Some(&0) {
        let reason = if bytes.len() > MAX_SESSION_BYTES {
            "размер TOML из stdin превышает 64 КиБ"
        } else {
            "канал запуска закрыт до получения настроек"
        };
        return Err(ConfigError::Session(io::Error::new(
            io::ErrorKind::InvalidData,
            reason,
        )));
    }
    bytes.pop();

    let input = std::str::from_utf8(&bytes).map_err(|_| {
        ConfigError::Session(io::Error::new(
            io::ErrorKind::InvalidData,
            "ожидается TOML в UTF-8",
        ))
    })?;
    parse(input)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nul_should_end_config_and_keep_control_channel_open() {
        let mut input = &b"[security]\naccess_token = \"example-secret-1234\"\0rest"[..];
        let config = read_session(&mut input, parse_host_toml).unwrap();
        assert_eq!(config.security.access_token.as_str(), "example-secret-1234");
        assert_eq!(input, b"rest");
    }

    #[test]
    fn eof_before_nul_must_not_start_an_unsupervised_host() {
        let input = b"[security]\naccess_token = \"example-secret-1234\"";
        assert!(read_session(&input[..], parse_host_toml).is_err());
    }

    #[test]
    fn invalid_utf8_should_not_expose_input() {
        let input = b"example-secret-1234\xff\0";
        let error = read_session(&input[..], parse_viewer_toml).unwrap_err();
        assert!(error.to_string().contains("UTF-8"));
        assert!(!format!("{error} {error:?}").contains("example-secret"));
    }

    #[test]
    fn session_should_reject_pasted_urls_and_escaped_nul_without_echoing_credentials() {
        let viewer = b"[connection]\nhost = \"rtsp://viewer:example-secret-1234@localhost\"\0";
        let host = b"[security]\naccess_token = \"example-secret-1234\\u0000\"\0";
        let viewer_error =
            read_session(&viewer[..], |s| validate_viewer(parse_viewer_toml(s)?)).unwrap_err();
        let host_error =
            read_session(&host[..], |s| validate_host(parse_host_toml(s)?)).unwrap_err();
        assert!(viewer_error.to_string().contains("connection.host"));
        assert!(host_error.to_string().contains("access_token"));
        for error in [viewer_error, host_error] {
            assert!(!format!("{error} {error:?}").contains("example-secret"));
        }
    }

    #[test]
    fn config_limit_should_exclude_the_delimiter_and_reject_truncation() {
        let mut bytes = vec![b' '; MAX_SESSION_BYTES];
        bytes.push(0);
        assert!(read_session(&bytes[..], parse_host_toml).is_ok());
        bytes[MAX_SESSION_BYTES] = b' ';
        let error = read_session(&bytes[..], parse_host_toml).unwrap_err();
        assert!(error.to_string().contains("64 КиБ"));
    }
}
