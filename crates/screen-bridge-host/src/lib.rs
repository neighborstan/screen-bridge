//! Host runtime для публикации screen stream через RTSP.

#![warn(missing_docs)]

mod auth;
mod diagnose;
mod peer_ip;
mod pipeline;
mod server;
mod session_limit;
mod subnet_guard;
mod url;

use std::net::Ipv4Addr;

use anyhow::{ensure, Context, Result};
use screen_bridge_core::config::{HostConfig, StopMode};
use screen_bridge_core::net::{parse_subnet, Subnet};
use screen_bridge_core::windows_network::{self, NetworkIdentity, NetworkWatch};

pub use diagnose::diagnose;
pub use screen_bridge_core::diagnostics::{resolve_bind_ip, Report as DiagnosticReport};
pub use url::{build_masked_rtsp_url, build_vlc_url};

use crate::pipeline::GstElementAvailability;
use crate::server::HostServer;
use crate::subnet_guard::SubnetGuard;

/// Запускает host RTSP server по уже загруженному и проверенному config.
pub fn run(config: HostConfig) -> Result<()> {
    run_with_stop_mode(config, StopMode::CtrlC)
}

/// Запускает Host до Ctrl+C или закрытия канала управления.
pub fn run_with_stop_mode(config: HostConfig, stop_mode: StopMode) -> Result<()> {
    let bind_ip = resolve_bind_ip(&config)?;
    let subnet_guard = SubnetGuard::new(&config.security.allow_subnet)?;
    gstreamer::init().context("не удалось инициализировать GStreamer")?;

    let availability = GstElementAvailability;
    let launch = pipeline::build_launch_string(&config.video, &config.capture, &availability)?;
    let network = monitor_home_network(bind_ip, &config, &stop_mode)?;
    let server = HostServer::start(
        bind_ip,
        &config.server,
        &config.security,
        &subnet_guard,
        &launch,
    )?;
    subnet_guard.log_startup_warning_if_any();

    println!("ScreenBridge host is ready.");
    println!("Bind: {}:{}", server.bind_ip(), server.port());
    println!("Path: {}", server.stream_path());
    println!(
        "RTSP URL: {}",
        build_masked_rtsp_url(&config, server.bind_ip())
    );
    println!(
        "Auth: Basic user={}, token={}",
        config.security.auth_user, config.security.access_token
    );
    if bind_ip.is_loopback() {
        println!("Этот Host доступен только на этом компьютере. Для подключения с другого ПК выберите адрес домашней сети.");
    } else {
        println!("Проверьте соединение на другом ПК через Viewer. Если подключиться не удаётся, выполните диагностику на обоих ПК.");
    }
    if matches!(stop_mode, StopMode::CtrlC) {
        println!("Press Ctrl+C to stop.");
    }
    server.run_until_stopped(stop_mode, network)?;

    Ok(())
}

// Привязка только к IPv4 не защищает от перехода на другую Wi-Fi сеть
// с теми же адресами. Наблюдатель проверяет сеть до открытия порта.
fn monitor_home_network(
    ip: Ipv4Addr,
    config: &HostConfig,
    mode: &StopMode,
) -> Result<Option<NetworkWatch>> {
    if ip.is_loopback() {
        return Ok(None);
    }
    let managed = matches!(mode, StopMode::Launcher(_))
        || std::env::var_os("SCREENBRIDGE_HOME_ONLY").is_some();
    if !managed {
        // Ручной CLI сохраняет явно заданные пользователем параметры bind.
        return Ok(None);
    }
    const SETUP: &str = "Для показа выберите частную сеть в ScreenBridge - Проверить подключение.";
    ensure!(ip.is_private(), SETUP);
    let expected = match mode {
        StopMode::Launcher(_) => NetworkIdentity {
            id: std::env::var("SCREENBRIDGE_HOME_NETWORK").context(SETUP)?,
            alias: std::env::var("SCREENBRIDGE_HOME_ADAPTER").context(SETUP)?,
            prefix: std::env::var("SCREENBRIDGE_HOME_PREFIX")
                .context(SETUP)?
                .parse()?,
        },
        StopMode::CtrlC => windows_network::private_network(ip)?,
    };
    let subnet = parse_subnet(&config.security.allow_subnet)?;
    let network = ipnet::Ipv4Net::new(ip, expected.prefix).context(SETUP)?;
    ensure!(
        network.network().is_private()
            && network.broadcast().is_private()
            && matches!(subnet, Subnet::V4(net) if network.contains(&net)),
        SETUP
    );
    Ok(Some(windows_network::watch_private_network(ip, &expected)?))
}
