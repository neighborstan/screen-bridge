//! Локальный снимок Windows. Права и настройки сети остаются без изменений.

use std::io::Read;
use std::net::Ipv4Addr;
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use ipnet::Ipv4Net;
use serde::Deserialize;

use crate::diagnostics::{Finding, Level, Role};
use crate::net::Subnet;

mod access;
mod rules;
mod watch;

pub use access::{home_access, private_network, HomeAccess, NetworkIdentity, Permission};
pub use watch::{watch_private_network, NetworkWatch};

#[derive(Default, Deserialize)]
struct Snapshot {
    listeners: Option<Vec<String>>,
    network: Option<Network>,
    restricted: Option<bool>,
    labels: Option<usize>,
    rules: Option<Vec<rules::Rule>>,
}

#[derive(Deserialize)]
struct Network {
    id: String,
    alias: String,
    prefix: u8,
    profile: String,
}

fn powershell(ip: Ipv4Addr, port: u16, mode: &str, label: &str) -> Option<Command> {
    let system =
        PathBuf::from(std::env::var_os("SystemRoot")?).join(r"System32\WindowsPowerShell\v1.0");
    if !system.is_absolute() {
        return None;
    }
    let mut command = Command::new(system.join("powershell.exe"));
    #[cfg(windows)]
    command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    command
        .current_dir(&system)
        .env("PSModulePath", system.join("Modules"))
        .env("SCREENBRIDGE_CHECK_IP", ip.to_string())
        .env("SCREENBRIDGE_CHECK_PORT", port.to_string())
        .env("SCREENBRIDGE_CHECK_MODE", mode)
        .env("SCREENBRIDGE_CHECK_LABEL", label)
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            include_str!("windows_network/inspect.ps1"),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    Some(command)
}

fn read_snapshot(ip: Ipv4Addr, port: u16, mode: &str, label: &str) -> Option<Snapshot> {
    let mut child = powershell(ip, port, mode, label)?.spawn().ok()?;

    // Вычитываем pipe сразу, иначе большой набор правил заблокирует процесс до таймаута.
    let stdout = child.stdout.take()?;
    let (send, receive) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        if stdout.take(1024 * 1024).read_to_end(&mut bytes).is_ok() {
            let _ = send.send(bytes);
        }
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => {
                let bytes = receive
                    .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                    .ok()?;
                return serde_json::from_slice(&bytes).ok();
            }
            Ok(Some(_)) => return None,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(40)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

fn finding(level: Level, code: &'static str, reason: impl Into<String>, action: &str) -> Finding {
    Finding::new(Role::Host, level, code, reason, action)
}

fn same_program(path: &str, program: &Path) -> bool {
    let normalize = |s: &str| s.trim_start_matches(r"\\?\").to_lowercase();
    program.is_absolute() && normalize(path) == normalize(&program.to_string_lossy())
}

fn listener(listeners: Option<&[String]>, program: &Path, port: u16) -> Finding {
    match listeners {
        Some([]) => finding(
            Level::Info,
            "PORT_IDLE",
            format!("На порту TCP {port} нет слушателя."),
            "Запустите показ на Host перед подключением Viewer.",
        ),
        Some(paths)
            if paths
                .iter()
                .any(|p| !p.is_empty() && !same_program(p, program)) =>
        {
            finding(
                Level::Error,
                "PORT_BUSY",
                format!("Порт TCP {port} слушает другая программа."),
                "Проверьте, не запущена ли другая копия Host.",
            )
        }
        Some([path]) if same_program(path, program) => finding(
            Level::Info,
            "PORT_HOST",
            format!("Этот Host слушает TCP {port}."),
            "Проверьте подключение с Viewer.",
        ),
        _ => finding(
            Level::Unknown,
            "PORT_UNKNOWN",
            format!("Владелец порта TCP {port} неизвестен."),
            "Проверьте слушающие процессы в мониторе ресурсов Windows.",
        ),
    }
}

/// Проверяет локальный порт и правила для выбранного IPv4 и конкретной копии Host.
pub fn inspect_host(ip: Ipv4Addr, port: u16, program: &Path, subnet: &Subnet) -> Vec<Finding> {
    let snapshot = read_snapshot(ip, port, "Inspect", "").unwrap_or_default();
    let mut results = vec![listener(snapshot.listeners.as_deref(), program, port)];
    if ip.is_loopback() {
        return results;
    }
    let Some(network) = snapshot.network else {
        results.push(finding(
            Level::Unknown,
            "PROFILE_UNKNOWN",
            format!("Профиль сети и правила Windows для {ip} неизвестны."),
            "Проверьте подключение адаптера и его профиль в параметрах Windows.",
        ));
        return results;
    };
    let description = format!(
        "{} ({ip}/{})",
        network.alias.replace(char::is_control, " "),
        network.prefix
    );
    if network.profile == "Public" {
        results.push(finding(
            Level::Warning,
            "PROFILE_PUBLIC",
            format!("Сеть {description} отмечена как общедоступная (Public)."),
            "Проверьте профиль в параметрах Windows. Частный профиль подходит только для доверенной домашней сети.",
        ));
    } else {
        results.push(finding(
            Level::Info,
            "PROFILE",
            format!("{description}, профиль {}.", network.profile),
            "",
        ));
    }
    if let (Ok(lan), Subnet::V4(allowed)) = (Ipv4Net::new(ip, network.prefix), subnet) {
        if allowed.prefix_len() != 0 && !lan.contains(allowed) {
            results.push(finding(
                Level::Warning,
                "SUBNET_MISMATCH",
                format!(
                    "Подсеть доступа {allowed} выходит за границы сети {}.",
                    lan.trunc()
                ),
                "Сверьте адрес Viewer и подсеть доступа Host.",
            ));
        }
    }
    if snapshot.restricted == Some(true) {
        results.push(finding(
            Level::Warning,
            "FIREWALL_POLICY",
            "Политика Windows ограничивает входящие подключения или применение локальных правил.",
            "Обратитесь к администратору сети.",
        ));
    }
    results.extend(rules::inspect(
        snapshot.rules,
        &network,
        ip,
        port,
        program,
        subnet,
    ));
    if results
        .iter()
        .any(|item| item.code.starts_with("FIREWALL_") && item.level != Level::Info)
    {
        results.push(finding(
            Level::Info,
            "HOST_PROGRAM",
            format!("Текущий Host - {}", program.display()),
            "",
        ));
    }
    results
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires local CIM access and a connected Windows LAN"]
    fn windows_snapshot_reads_own_loopback_listener_and_lan_profile() {
        let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let program = std::env::current_exe().unwrap();
        let port = listener.local_addr().unwrap().port();
        let local = inspect_host(Ipv4Addr::LOCALHOST, port, &program, &Subnet::Any);
        assert_eq!(local.len(), 1);
        assert_eq!(local[0].code, "PORT_HOST");
        let lan = crate::net::local_ipv4()
            .unwrap()
            .into_iter()
            .filter_map(|ip| read_snapshot(ip, 8554, "Inspect", ""))
            .find(|snap| snap.network.is_some())
            .unwrap();
        assert!(lan.rules.is_some());
        assert!(lan.restricted.is_some());
    }

    #[test]
    fn distinguishes_listener_owner_and_unknown_state() {
        let program = Path::new(r"\\?\C:\App\Host.exe");
        let check = |paths: Option<&[String]>| listener(paths, program, 9001).code;
        assert_eq!(check(None), "PORT_UNKNOWN");
        assert_eq!(check(Some(&[])), "PORT_IDLE");
        assert_eq!(check(Some(&[String::new()])), "PORT_UNKNOWN");
        assert_eq!(check(Some(&[r"c:\app\host.exe".into()])), "PORT_HOST");
        assert_eq!(check(Some(&[r"D:\app\host.exe".into()])), "PORT_BUSY");
    }
}
