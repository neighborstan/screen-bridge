//! Проверка Viewer без запуска воспроизведения и передачи учетных данных.

use std::path::Path;

use gstreamer::{self as gst, prelude::*};
use screen_bridge_core::config::{load_viewer, load_viewer_session, ViewerConfig};
use screen_bridge_core::diagnostics::{
    config_error, config_required, diagnose_viewer, Finding, Level, Report, Role,
};

use crate::pipeline::{build_launch, VideoSink};

/// Проверяет файл Viewer или сеанс из stdin при пути "-". Подключается только по TCP.
pub fn diagnose(config_path: Option<&Path>) -> Report {
    let mut report = Report::default();
    let Some(path) = config_path else {
        report.push(config_required(Role::Viewer));
        return report;
    };
    let loaded = if path.as_os_str() == "-" {
        load_viewer_session().map(|(config, _)| config)
    } else {
        load_viewer(path)
    };
    match loaded {
        Ok(config) => {
            report = diagnose_viewer(&config);
            report.push(check_video(&config));
        }
        Err(error) => report.push(config_error(Role::Viewer, &error)),
    }
    report
}

fn check_video(config: &ViewerConfig) -> Finding {
    let error = |reason| {
        Finding::new(
            Role::Viewer,
            Level::Error,
            "VIEWER_VIDEO",
            reason,
            "Проверьте комплект GStreamer для Viewer.",
        )
    };
    if gst::init().is_err() {
        return error("Не удалось запустить GStreamer.");
    }

    // decodebin выбирает декодер при получении потока. Наличие самого
    // decodebin не гарантирует, что доступен хоть один декодер H.264.
    let caps = gst::Caps::builder("video/x-h264").build();
    let decoders = gst::ElementFactory::factories_with_type(
        gst::ElementFactoryType::DECODER | gst::ElementFactoryType::MEDIA_VIDEO,
        gst::Rank::MARGINAL,
    );
    if !decoders
        .iter()
        .any(|decoder| decoder.can_sink_any_caps(&caps) && decoder.load().is_ok())
    {
        return error("Не найден доступный декодер H.264.");
    }

    for sink in [VideoSink::D3d11, VideoSink::Auto] {
        let launch = build_launch(config, sink);
        if gst::parse::launch(launch.raw()).is_ok() {
            return Finding::new(
                Role::Viewer,
                Level::Info,
                "VIEWER_VIDEO_OK",
                "Найден декодер H.264. GStreamer собрал цепочку Viewer без запуска видео.",
                "",
            );
        }
    }
    error("Не удалось собрать цепочку приема и вывода видео.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_config_must_not_probe_a_default_endpoint() {
        for path in [None, Some(Path::new("missing-config-for-viewer-test.toml"))] {
            let report = diagnose(path);
            assert!(report.has_errors());
            assert_eq!(report.findings.len(), 1);
            assert!(!report.to_string().contains("8554"));
        }
    }
}
