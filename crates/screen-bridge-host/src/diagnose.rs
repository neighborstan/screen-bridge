//! Проверка выбранных настроек Host без публикации потока и захвата экрана.

use std::{env, path::Path};

use screen_bridge_core::config::{load_host, load_host_session, HostConfig};
use screen_bridge_core::diagnostics::{
    config_error, config_required, diagnose_host, Finding, Level, Report, Role,
};

use crate::pipeline::{self, GstElementAvailability};

/// Проверяет файл Host или сеанс из stdin при пути "-". Не подставляет настройки по умолчанию.
pub fn diagnose(config_path: Option<&Path>) -> Report {
    let mut report = Report::default();
    let Some(path) = config_path else {
        report.push(config_required(Role::Host));
        return report;
    };
    let loaded = if path.as_os_str() == "-" {
        load_host_session().map(|(config, _)| config)
    } else {
        load_host(path)
    };
    let config = match loaded {
        Ok(config) => config,
        Err(error) => {
            report.push(config_error(Role::Host, &error));
            return report;
        }
    };

    match env::current_exe() {
        Ok(program) => report = diagnose_host(&config, &program),
        Err(_) => report.push(Finding::new(
            Role::Host,
            Level::Unknown,
            "HOST_PATH",
            "Не удалось определить путь к программе Host для проверки сети.",
            "Запустите проверку из той же папки, что и Host.",
        )),
    }
    report.push(check_video(&config));
    report
}

fn check_video(config: &HostConfig) -> Finding {
    let error = |reason| {
        Finding::new(
            Role::Host,
            Level::Error,
            "HOST_VIDEO",
            reason,
            "Проверьте комплект GStreamer для Host и выбранный кодировщик.",
        )
    };
    if gstreamer::init().is_err() {
        return error("Не удалось запустить GStreamer.");
    }
    let availability = GstElementAvailability;
    let Ok(launch) = pipeline::build_launch_string(&config.video, &config.capture, &availability)
    else {
        return error(if config.video.encoder == "software_only" {
            "Для режима software_only требуется кодировщик x264enc."
        } else {
            "Не найден поддерживаемый кодировщик H.264."
        });
    };
    // Состояние NULL проверяет сборку фактической цепочки без начала захвата.
    if gstreamer::parse::launch(&launch).is_err() {
        return error("Не удалось собрать цепочку захвата и кодирования H.264.");
    }
    Finding::new(
        Role::Host,
        Level::Info,
        "HOST_VIDEO_OK",
        "GStreamer собрал цепочку захвата и кодирования H.264 без запуска показа.",
        "",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_config_must_not_probe_a_default_endpoint() {
        for path in [None, Some(Path::new("missing-config-for-host-test.toml"))] {
            let report = diagnose(path);
            assert!(report.has_errors());
            assert_eq!(report.findings.len(), 1);
            assert!(!report.to_string().contains("8554"));
        }
    }
}
