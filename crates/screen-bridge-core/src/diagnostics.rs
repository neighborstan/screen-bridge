//! Общие проверки Host и Viewer. Для отчета собираем только явно разрешенные
//! поля, без исходного TOML, адресов RTSP и вывода сторонних библиотек.

use std::fmt;
use std::net::Ipv4Addr;
use std::path::Path;
use std::time::Duration;

use crate::config::{ConfigError, HostConfig, ViewerConfig};
use crate::net::{self, Subnet, TcpPreflightConnectKind as Kind, TcpPreflightError};
use crate::windows_network;

/// На каком компьютере выполняется проверка.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// Компьютер с экраном.
    Host,
    /// Компьютер для просмотра.
    Viewer,
}

/// Итог одной проверки.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    /// Проверка дала результат.
    Info,
    /// Настройки требуют внимания.
    Warning,
    /// Найдено препятствие для запуска или подключения.
    Error,
    /// Нет достаточных данных для вывода.
    Unknown,
}

/// Одна понятная пользователю строка диагностики.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    /// Проверяемая роль.
    pub role: Role,
    /// Важность результата.
    pub level: Level,
    /// Короткий стабильный код, по которому можно найти причину.
    pub code: &'static str,
    /// Наблюдение без секретов.
    pub reason: String,
    /// Следующий шаг, если он требуется.
    pub action: String,
}

impl Finding {
    /// Создает результат из описания причины и рекомендации.
    pub fn new(
        role: Role,
        level: Level,
        code: &'static str,
        reason: impl Into<String>,
        action: impl Into<String>,
    ) -> Self {
        Self {
            role,
            level,
            code,
            reason: reason.into(),
            action: action.into(),
        }
    }
}

impl fmt::Display for Finding {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        let level = match self.level {
            Level::Info => "",
            Level::Warning => "Внимание. ",
            Level::Error => "Ошибка. ",
            Level::Unknown => "Не удалось проверить. ",
        };
        write!(
            out,
            "[{}] {:?}. {level}{}",
            self.code, self.role, self.reason
        )?;
        if !self.action.is_empty() {
            write!(out, " {}", self.action)?;
        }
        Ok(())
    }
}

impl std::error::Error for Finding {}

/// Диагностика одного запуска. Порядок проверок сохраняется в выводе.
#[derive(Debug, Default)]
pub struct Report {
    /// Собранные результаты.
    pub findings: Vec<Finding>,
}

impl Report {
    /// Записывает еще одно наблюдение.
    pub fn push(&mut self, result: Finding) {
        self.findings.push(result);
    }

    /// Есть ли подтвержденная ошибка.
    pub fn has_errors(&self) -> bool {
        self.findings.iter().any(|item| item.level == Level::Error)
    }

    /// Возвращает только отчет, пропуская посторонний вывод среды выполнения.
    pub fn from_output(stdout: &str) -> Option<&str> {
        let (_, text) = stdout.split_once(HEADER)?;
        let (body, _) = text.split_once(FOOTER)?;
        let body = body.trim();
        (!body.is_empty() && body.lines().all(|line| line.starts_with('['))).then_some(body)
    }
}

const HEADER: &str = "--- ScreenBridge ---";
const FOOTER: &str = "--- End ScreenBridge ---";

impl fmt::Display for Report {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(out, "{HEADER}")?;
        for finding in &self.findings {
            writeln!(out, "{finding}")?;
        }
        write!(out, "{FOOTER}")
    }
}

/// Запуск диагностики из консоли требует явного источника настроек.
pub fn config_required(role: Role) -> Finding {
    Finding::new(
        role,
        Level::Error,
        "CONFIG_REQUIRED",
        "Не указан файл настроек.",
        "Укажите --config и путь к файлу своей роли.",
    )
}

/// Преобразует ошибку в безопасное сообщение без пользовательских значений.
pub fn config_error(role: Role, error: &ConfigError) -> Finding {
    let (code, reason, action) = match error {
        ConfigError::Read { .. } => (
            "CONFIG_READ",
            "Не удалось прочитать файл настроек.".into(),
            "Проверьте наличие файла и права на чтение.",
        ),
        ConfigError::Session(_) => (
            "CONFIG_SESSION",
            "Не удалось прочитать параметры сеанса.".into(),
            "Откройте ScreenBridge заново.",
        ),
        ConfigError::Toml { location } => (
            "CONFIG_TOML",
            format!("Не удалось разобрать TOML{location}."),
            "Проверьте кавычки, имена полей и типы значений.",
        ),
        ConfigError::PlaceholderAccessToken => (
            "CONFIG_KEY",
            "Оставлен ключ из примера.".into(),
            "Укажите одинаковый новый access_token на обоих ПК.",
        ),
        ConfigError::InvalidSubnet { .. } => (
            "CONFIG_SUBNET",
            "Неверная подсеть.".into(),
            "Проверьте security.allow_subnet в host.toml.",
        ),
        ConfigError::InvalidValue { field, .. } => (
            "CONFIG_FIELD",
            format!("Не подходит значение поля {field}."),
            "Сверьте его с примером для этой роли.",
        ),
    };
    Finding::new(role, Level::Error, code, reason, action)
}

/// Выбирает тот же адрес для диагностики и фактического запуска Host.
pub fn resolve_bind_ip(config: &HostConfig) -> Result<Ipv4Addr, Finding> {
    let requested = config.server.bind_ip;
    if let Some(ip) = requested {
        // Явная настройка для локальных проверок или совместимости с 0.1.0.
        if ip.is_loopback() || ip.is_unspecified() {
            return Ok(ip);
        }
    }
    let addresses = net::local_ipv4().map_err(|_| {
        Finding::new(
            Role::Host,
            Level::Error,
            "HOST_INTERFACES",
            "Не удалось получить список сетей.",
            "Проверьте сетевые адаптеры Windows.",
        )
    })?;
    select_address(requested, &addresses)
}

fn select_address(
    requested: Option<Ipv4Addr>,
    addresses: &[Ipv4Addr],
) -> Result<Ipv4Addr, Finding> {
    let (code, message) = match (requested, addresses) {
        (Some(ip), _) if addresses.contains(&ip) => return Ok(ip),
        (Some(ip), _) => (
            "HOST_ADDRESS",
            format!("Адрес {ip} не найден на активном адаптере домашней сети."),
        ),
        (None, [ip]) => return Ok(*ip),
        (None, []) => (
            "HOST_NO_LAN",
            "Нет активного IPv4 домашней сети.".to_owned(),
        ),
        (None, _) => (
            "HOST_AMBIGUOUS",
            format!("Найдено несколько адресов {addresses:?}."),
        ),
    };
    Err(Finding::new(
        Role::Host,
        Level::Error,
        code,
        message,
        "Выберите сеть показа или укажите ее IPv4 в server.bind_ip.",
    ))
}

/// Проверяет локальные настройки Host, не запуская показ и не меняя правила.
pub fn diagnose_host(config: &HostConfig, program: &Path) -> Report {
    let mut report = Report::default();
    let ip = match resolve_bind_ip(config) {
        Ok(ip) => ip,
        Err(problem) => {
            report.push(problem);
            return report;
        }
    };
    let port = config.server.port;
    let Ok(subnet) = net::parse_subnet(&config.security.allow_subnet) else {
        report.push(Finding::new(
            Role::Host,
            Level::Error,
            "CONFIG_SUBNET",
            "Неверная подсеть.",
            "Проверьте security.allow_subnet.",
        ));
        return report;
    };
    let (level, code, reason, action) = if ip.is_loopback() {
        (
            Level::Warning,
            "HOST_LOCAL",
            "Этот Host доступен только на этом компьютере.",
            "Для второго ПК выберите домашнюю сеть и ее подсеть.",
        )
    } else if ip.is_unspecified() {
        (
            Level::Warning,
            "HOST_ALL",
            "Выбраны все адаптеры.",
            "Укажите один IPv4 домашней сети в server.bind_ip.",
        )
    } else {
        (
            Level::Info,
            "HOST_LAN",
            "Выбран адрес показа.",
            "Проверьте подключение с Viewer на другом ПК.",
        )
    };
    report.push(Finding::new(
        Role::Host,
        level,
        code,
        format!("{reason} TCP {ip}:{port}."),
        action,
    ));
    if matches!(subnet, Subnet::Any) || matches!(subnet, Subnet::V4(net) if net.prefix_len() == 0) {
        report.push(Finding::new(
            Role::Host,
            Level::Warning,
            "HOST_SUBNET_ANY",
            "Нет ограничения по подсети.",
            "Укажите подсеть Viewer в security.allow_subnet.",
        ));
    } else if let Subnet::V4(net) = subnet {
        if ip.is_loopback() && !net.contains(&ip) {
            report.push(Finding::new(
                Role::Host,
                Level::Error,
                "HOST_LOCAL_DENIED",
                "Подсеть не допускает локальный Viewer.",
                "Для локальной проверки разрешите 127.0.0.1/32.",
            ));
        } else if !ip.is_loopback() {
            report.push(Finding::new(
                Role::Host,
                Level::Info,
                "HOST_SUBNET",
                format!("Адрес Viewer должен входить в {}.", net.trunc()),
                "",
            ));
        }
    }
    if !ip.is_unspecified() {
        report
            .findings
            .extend(windows_network::inspect_host(ip, port, program, &subnet));
    }
    report
}

fn is_local(host: &str) -> bool {
    host.trim_end_matches('.').eq_ignore_ascii_case("localhost")
        || host.parse::<Ipv4Addr>().is_ok_and(|ip| {
            ip.is_loopback() || net::local_ipv4().is_ok_and(|ips| ips.contains(&ip))
        })
}

/// Проверяет TCP без отправки ключа и без запроса RTSP.
pub fn diagnose_viewer(config: &ViewerConfig) -> Report {
    let mut report = Report::default();
    let host = &config.connection.host;
    let port = config.connection.port;
    let result = net::check_tcp_route(host, port, Duration::from_secs(3));
    if is_local(host)
        || result.as_ref().is_ok_and(|route| {
            route.peer.ip().is_loopback() || route.local == Some(route.peer.ip())
        })
    {
        report.push(Finding::new(
            Role::Viewer,
            Level::Warning,
            "VIEWER_LOCAL",
            "Viewer обращается к этому же ПК.",
            "Для другого ПК введите IPv4 из окна Host.",
        ));
    }
    match result {
        Ok(route) => report.push(Finding::new(
            Role::Viewer,
            Level::Info,
            "TCP_OK",
            match route.local {
                Some(ip) => format!("Получен ответ TCP от {} через {ip}.", route.peer),
                None => format!("Порт {} отвечает по TCP.", route.peer),
            },
            "Ключ и видео не проверялись.",
        )),
        Err(error) => report.push(tcp_failure(host, port, &error)),
    }
    report
}

/// Одинаковая подсказка для неудачного подключения и для диагностики.
pub fn tcp_failure(host: &str, port: u16, error: &TcpPreflightError) -> Finding {
    let (code, message, action) = match error {
        TcpPreflightError::Resolve { .. } | TcpPreflightError::NoAddresses { .. } => (
            "DNS_FAILED",
            "Не удалось определить адрес.",
            "Введите IPv4 из окна Host.",
        ),
        TcpPreflightError::Connect {
            kind: Kind::Refused,
            ..
        } => (
            "TCP_REFUSED",
            "Получен отказ в подключении.",
            "Запустите Host и сверьте адрес и порт.",
        ),
        TcpPreflightError::Connect {
            kind: Kind::Timeout,
            ..
        } => (
            "TCP_TIMEOUT",
            "Нет ответа.",
            "Сверьте адрес и сеть обоих ПК. На ПК с экраном запустите проверку Host.",
        ),
        TcpPreflightError::Connect {
            kind: Kind::Unreachable,
            ..
        } => (
            "TCP_UNREACHABLE",
            "Нет маршрута до Host.",
            "Проверьте Wi-Fi, Ethernet и выбранный адаптер при включенном VPN.",
        ),
        TcpPreflightError::Connect {
            kind: Kind::Other, ..
        } => (
            "TCP_OTHER",
            "Соединение не установлено.",
            "Проверьте сеть и повторите проверку на обоих ПК.",
        ),
    };
    let action = if is_local(host) {
        "Запустите Host на этом ПК или введите адрес другого компьютера."
    } else {
        action
    };
    Finding::new(
        Role::Viewer,
        Level::Error,
        code,
        format!("TCP {host}:{port}. {message}"),
        action,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn ambiguous_and_stale_addresses_need_explicit_choice() {
        let lan = Ipv4Addr::new(192, 168, 0, 2);
        let vpn = Ipv4Addr::new(10, 0, 0, 1);
        assert_eq!(
            select_address(None, &[lan, vpn]).unwrap_err().code,
            "HOST_AMBIGUOUS"
        );
        assert_eq!(
            select_address(Some(vpn), &[lan]).unwrap_err().code,
            "HOST_ADDRESS"
        );
        assert_eq!(select_address(None, &[lan]).unwrap(), lan);
        assert_eq!(select_address(Some(lan), &[vpn, lan]).unwrap(), lan);
        assert_eq!(select_address(None, &[]).unwrap_err().code, "HOST_NO_LAN");
    }

    #[test]
    fn viewer_only_checks_tcp_and_does_not_send_credentials() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut config = ViewerConfig::default();
        config.connection.host = "127.0.0.1".into();
        config.connection.port = listener.local_addr().unwrap().port();
        let report = diagnose_viewer(&config);
        assert!(!report.has_errors());
        assert_eq!(report.findings[0].code, "VIEWER_LOCAL");
        assert_eq!(report.findings[1].code, "TCP_OK");
        let (mut client, _) = listener.accept().unwrap();
        assert_eq!(std::io::Read::read(&mut client, &mut [0]).unwrap(), 0);
    }

    #[test]
    fn time_budget_is_shared_by_the_whole_tcp_check() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let host = "127.0.0.1";
        let port = listener.local_addr().unwrap().port();
        let error = net::check_tcp_connect(host, port, Duration::ZERO).unwrap_err();
        let failure = tcp_failure(host, port, &error);
        assert_eq!(failure.code, "TCP_TIMEOUT");
        assert!(!failure.action.contains("брандмауэр"));
    }

    #[test]
    fn errors_identify_the_stage_without_echoing_raw_details() {
        let host = "10.0.0.1";
        let port = 9876;
        for (kind, code) in [
            (Kind::Timeout, "TCP_TIMEOUT"),
            (Kind::Refused, "TCP_REFUSED"),
            (Kind::Unreachable, "TCP_UNREACHABLE"),
            (Kind::Other, "TCP_OTHER"),
        ] {
            let error = TcpPreflightError::Connect {
                host: host.into(),
                port,
                timeout_ms: 100,
                kind,
                attempts: "secret".into(),
            };
            let failure = tcp_failure(host, port, &error);
            assert_eq!(failure.code, code);
            assert!(!failure.to_string().contains("secret"));
        }
        let error = TcpPreflightError::NoAddresses {
            host: "test".into(),
            port,
        };
        assert_eq!(tcp_failure("test", port, &error).code, "DNS_FAILED");
    }

    #[test]
    fn window_only_shows_complete_report_without_raw_output() {
        let mut report = Report::default();
        report.push(config_required(Role::Host));
        let out = format!("secret\n{report}\nsecret");
        assert_eq!(
            Report::from_output(&out).unwrap(),
            report.findings[0].to_string()
        );
        assert!(Report::from_output("secret").is_none());
        assert!(Report::from_output(&format!("{HEADER}\nsecret\n{FOOTER}")).is_none());
    }
}
