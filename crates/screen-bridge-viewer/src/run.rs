//! Запуск viewer playback pipeline и обработка GStreamer bus messages.

use std::fmt;
use std::sync::mpsc;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use gstreamer::prelude::*;
use gstreamer::{self as gst, MessageView};
use screen_bridge_core::config::{StopMode, ViewerConfig};
use screen_bridge_core::diagnostics::tcp_failure;
use screen_bridge_core::net;

use crate::pipeline::{self, VideoSink, ViewerLaunch};

const TCP_PREFLIGHT_TIMEOUT: Duration = Duration::from_secs(3);

/// Запускает viewer playback по уже загруженному и проверенному config.
pub fn run(config: ViewerConfig) -> Result<()> {
    run_with_stop_mode(config, StopMode::CtrlC)
}

/// Запускает Viewer до конца потока, Ctrl+C или закрытия канала управления.
pub fn run_with_stop_mode(config: ViewerConfig, mode: StopMode) -> Result<()> {
    check_rtsp_tcp_preflight(&config)?;
    gst::init().context("не удалось инициализировать GStreamer")?;

    let stop_receiver = match mode {
        StopMode::CtrlC => {
            let (stop_sender, stop_receiver) = mpsc::channel();
            ctrlc::set_handler(move || {
                let _ = stop_sender.send(());
            })
            .context("не удалось установить Ctrl+C handler")?;
            println!("Press Ctrl+C to stop.");
            stop_receiver
        }
        StopMode::Launcher(closed) => closed,
    };

    let primary = pipeline::build_launch(&config, VideoSink::D3d11);
    let result = match run_launch(&primary, &config, &stop_receiver) {
        Err(error) if error.can_retry_with_fallback() => {
            tracing::warn!(
                error = error.to_string(),
                "Primary viewer sink failed; retrying with autovideosink"
            );
            let fallback = pipeline::build_launch(&config, VideoSink::Auto);
            run_launch(&fallback, &config, &stop_receiver)
        }
        result => result,
    };
    result.inspect_err(|error| {
        tracing::error!(sink = ?error.sink, error = %error, "Просмотр прерван");
    })?;
    Ok(())
}

fn check_rtsp_tcp_preflight(config: &ViewerConfig) -> Result<()> {
    let host = &config.connection.host;
    let port = config.connection.port;

    match net::check_tcp_connect(host, port, TCP_PREFLIGHT_TIMEOUT) {
        Ok(()) => {
            tracing::info!(
                host,
                port,
                "RTSP host TCP preflight succeeded before GStreamer playback"
            );
            Ok(())
        }
        Err(error) => {
            let failure = tcp_failure(host, port, &error);
            tracing::warn!(host, port, error = %failure, "Не удалось подключиться по TCP");
            bail!("не удалось подключиться к RTSP host по TCP. {failure}");
        }
    }
}

fn run_launch(
    launch: &ViewerLaunch,
    config: &ViewerConfig,
    stop_receiver: &mpsc::Receiver<()>,
) -> Result<(), PlaybackFailure> {
    if stop_requested(stop_receiver) {
        return Ok(());
    }
    tracing::info!(
        sink = ?launch.sink(),
        pipeline = launch.sanitized(),
        "Starting ScreenBridge viewer pipeline"
    );

    let element = gst::parse::launch(launch.raw())
        .map_err(|error| PlaybackFailure::from_message(launch.sink(), &error.to_string()))?;
    let pipeline = element
        .dynamic_cast::<gst::Pipeline>()
        .map_err(|_| PlaybackFailure::playback(launch.sink()))?;
    let source = pipeline
        .by_name("source")
        .ok_or_else(|| PlaybackFailure::playback(launch.sink()))?;
    let connection = &config.connection;
    let location = format!(
        "rtsp://{}:{}{}",
        connection.host, connection.port, connection.stream_path
    );
    source.set_property("location", location);
    source.set_property("user-id", &connection.auth_user);
    source.set_property("user-pw", connection.access_token.as_str());

    let result = play_pipeline(&pipeline, launch.sink(), stop_receiver);
    stop_pipeline(&pipeline);
    result
}

fn stop_requested(stop_receiver: &mpsc::Receiver<()>) -> bool {
    !matches!(stop_receiver.try_recv(), Err(mpsc::TryRecvError::Empty))
}

fn play_pipeline(
    pipeline: &gst::Pipeline,
    sink: VideoSink,
    stop_receiver: &mpsc::Receiver<()>,
) -> Result<(), PlaybackFailure> {
    let bus = pipeline
        .bus()
        .ok_or_else(|| PlaybackFailure::playback(sink))?;
    if pipeline.set_state(gst::State::Playing).is_err() {
        // При синхронном отказе причина уже может быть в очереди GStreamer.
        if let Some(message) = bus.pop_filtered(&[gst::MessageType::Error]) {
            if let MessageView::Error(error) = message.view() {
                return playback_failure_from_bus_error(error, sink).into_result();
            }
        }
        return Err(PlaybackFailure::playback(sink));
    }

    println!("ScreenBridge viewer is running.");

    loop {
        if stop_requested(stop_receiver) {
            tracing::info!("Stop requested; stopping viewer");
            return Ok(());
        }

        if let Some(message) = bus.timed_pop_filtered(
            gst::ClockTime::from_mseconds(100),
            &[gst::MessageType::Error, gst::MessageType::Eos],
        ) {
            match message.view() {
                MessageView::Eos(..) => {
                    tracing::info!("Viewer pipeline received EOS");
                    return Ok(());
                }
                MessageView::Error(error) => {
                    return playback_failure_from_bus_error(error, sink).into_result();
                }
                _ => {}
            }
        }

        std::thread::sleep(Duration::from_millis(10));
    }
}

fn playback_failure_from_bus_error(
    error: &gstreamer::message::Error,
    sink: VideoSink,
) -> PlaybackFailure {
    let source = error
        .src()
        .map(|source| source.path_string())
        .unwrap_or_else(|| "unknown".into());
    let debug = error
        .debug()
        .map(|debug| format!("; debug={debug}"))
        .unwrap_or_default();
    let message = format!(
        "GStreamer error from {source}: {error}{debug}",
        error = error.error()
    );
    PlaybackFailure::from_message(sink, &message)
}

fn stop_pipeline(pipeline: &gst::Pipeline) {
    if let Err(error) = pipeline.set_state(gst::State::Null) {
        tracing::warn!(
            error = error.to_string(),
            "Failed to set viewer pipeline to Null"
        );
    }
}

fn classify_failure(message: &str) -> PlaybackFailureKind {
    let lower = message.to_ascii_lowercase();

    if lower.contains("output window was closed") {
        return PlaybackFailureKind::Closed;
    }

    if lower.contains("unauthorized")
        || lower.contains("not authorized")
        || lower.contains("authentication")
        || lower.contains("401")
    {
        return PlaybackFailureKind::Auth;
    }

    if lower.contains("could not connect")
        || lower.contains("failed to connect")
        || lower.contains("timed out")
        || lower.contains("timeout")
        || lower.contains("service unavailable")
        || lower.contains("503")
    {
        return PlaybackFailureKind::Network;
    }

    if lower.contains("d3d11") || lower.contains("direct3d") || lower.contains("videosink") {
        return PlaybackFailureKind::Sink;
    }

    PlaybackFailureKind::Playback
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
enum PlaybackFailureKind {
    Auth,
    Network,
    Playback,
    Sink,
    Closed,
}

#[derive(Debug)]
struct PlaybackFailure {
    sink: VideoSink,
    kind: PlaybackFailureKind,
}

impl PlaybackFailure {
    fn playback(sink: VideoSink) -> Self {
        Self {
            sink,
            kind: PlaybackFailureKind::Playback,
        }
    }

    // Сообщение GStreamer может включать URL, заголовок Basic или экранированный
    // пароль. За границы классификации передаем только тип сбоя.
    fn from_message(sink: VideoSink, message: &str) -> Self {
        Self {
            sink,
            kind: classify_failure(message),
        }
    }

    fn into_result(self) -> Result<(), Self> {
        // D3D11 сообщает о закрытии окна пользователем через ошибку шины.
        if self.kind == PlaybackFailureKind::Closed {
            return Ok(());
        }
        Err(self)
    }

    fn can_retry_with_fallback(&self) -> bool {
        self.sink == VideoSink::D3d11 && self.kind == PlaybackFailureKind::Sink
    }
}

impl fmt::Display for PlaybackFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self.kind {
            PlaybackFailureKind::Auth => {
                "ошибка RTSP authentication. Проверьте имя и ключ текущего сеанса."
            }
            PlaybackFailureKind::Network => {
                "Ошибка соединения RTSP. Проверьте адрес и состояние Host."
            }
            PlaybackFailureKind::Playback => {
                "ошибка GStreamer playback. Проверьте видеокомпоненты и поток Host."
            }
            PlaybackFailureKind::Sink => {
                "ошибка GStreamer playback. Не удалось вывести видео на экран."
            }
            PlaybackFailureKind::Closed => "Окно просмотра закрыто.",
        })
    }
}

impl std::error::Error for PlaybackFailure {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_failure_should_detect_auth_errors() {
        // Given
        let message = "GStreamer error: 401 Unauthorized";

        // When
        let result = classify_failure(message);

        // Then
        assert_eq!(result, PlaybackFailureKind::Auth);
    }

    #[test]
    fn classify_failure_should_detect_network_errors() {
        // Given
        let message = "GStreamer error: Could not connect to server";

        // When
        let result = classify_failure(message);

        // Then
        assert_eq!(result, PlaybackFailureKind::Network);
    }

    #[test]
    fn d3d11_playback_error_should_allow_fallback_retry_once() {
        let message = "missing element d3d11videosink";
        let failure = PlaybackFailure::from_message(VideoSink::D3d11, message);
        assert!(failure.can_retry_with_fallback());
        let fallback = PlaybackFailure::from_message(VideoSink::Auto, message);
        assert!(!fallback.can_retry_with_fallback());
    }

    #[test]
    fn closing_video_window_should_stop_without_fallback() {
        for sink in [VideoSink::D3d11, VideoSink::Auto] {
            let error =
                PlaybackFailure::from_message(sink, "D3D11VideoSink: Output window was closed");
            assert!(error.into_result().is_ok());
        }
    }

    #[test]
    fn auth_failure_should_hide_raw_messages_and_not_retry() {
        let message =
            "401 Unauthorized d3d11videosink rtsp://user:secret%22@127.0.0.1 Basic dXNlcjpwYXNz";
        let error = PlaybackFailure::from_message(VideoSink::D3d11, message);
        assert!(!error.can_retry_with_fallback());
        let output = format!("{error} {error:?}");
        assert!(output.contains("RTSP authentication"));
        assert!(!output.contains("secret"));
        assert!(!output.contains("dXNlcjpwYXNz"));
    }
}
