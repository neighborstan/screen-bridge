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

use anyhow::{Context, Result};
use screen_bridge_core::config::{HostConfig, StopMode};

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
    server.run_until_stopped(stop_mode)?;

    Ok(())
}
