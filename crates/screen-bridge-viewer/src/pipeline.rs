//! Статическая схема Viewer. Адрес и учетные данные задаются свойствами
//! rtspsrc только при воспроизведении, вне строки для парсера и журнала.

use screen_bridge_core::config::ViewerConfig;

/// Вариант video sink для viewer pipeline.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum VideoSink {
    /// Primary Windows sink через Direct3D 11.
    D3d11,
    /// Fallback sink с автоматическим выбором доступного video sink.
    Auto,
}

impl VideoSink {
    fn description(self) -> &'static str {
        match self {
            Self::D3d11 => "d3d11videosink sync=false",
            Self::Auto => "videoconvert ! autovideosink sync=false",
        }
    }
}

/// Описание цепочки Viewer без адреса и учетных данных.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct ViewerLaunch {
    description: String,
    sink: VideoSink,
}

impl ViewerLaunch {
    /// Возвращает строку для GStreamer без настроек подключения.
    pub fn raw(&self) -> &str {
        &self.description
    }

    /// Возвращает ту же строку для записи в журнал.
    pub fn sanitized(&self) -> &str {
        &self.description
    }

    /// Возвращает выбранный способ вывода видео.
    pub fn sink(&self) -> VideoSink {
        self.sink
    }
}

/// Строит цепочку воспроизведения для выбранного способа вывода видео.
pub fn build_launch(config: &ViewerConfig, sink: VideoSink) -> ViewerLaunch {
    let description = format!(
        "rtspsrc name=source protocols=tcp latency={latency} \
         ! rtph264depay ! h264parse ! decodebin ! {output}",
        latency = config.playback.latency_ms,
        output = sink.description(),
    );
    ViewerLaunch { description, sink }
}

#[cfg(test)]
mod tests {
    use screen_bridge_core::config::ViewerConfig;
    use screen_bridge_core::Secret;

    use super::*;

    fn viewer_config() -> ViewerConfig {
        let mut config = ViewerConfig::default();
        config.connection.host = "192.168.1.151".to_owned();
        config.connection.access_token = Secret::new("valid-token-1234");
        config
    }

    #[test]
    fn launch_string_should_include_rtsp_tcp_and_h264_chain() {
        // Given
        let config = viewer_config();

        // When
        let launch = build_launch(&config, VideoSink::D3d11);

        // Then
        assert!(launch.raw().contains("rtspsrc"));
        assert!(launch.raw().contains("name=source"));
        assert!(launch.raw().contains("protocols=tcp"));
        assert!(launch.raw().contains("latency=100"));
        assert!(launch.raw().contains("rtph264depay"));
        assert!(launch.raw().contains("h264parse"));
        assert!(launch.raw().contains("decodebin"));
        assert!(launch.raw().contains("d3d11videosink sync=false"));
    }

    #[test]
    fn fallback_launch_string_should_use_autovideosink() {
        // Given
        let config = viewer_config();

        // When
        let launch = build_launch(&config, VideoSink::Auto);

        // Then
        assert_eq!(launch.sink(), VideoSink::Auto);
        assert!(launch
            .raw()
            .contains("videoconvert ! autovideosink sync=false"));
        assert!(!launch.raw().contains("d3d11videosink"));
    }

    #[test]
    fn launch_and_debug_should_omit_credentials_and_location_even_with_quotes() {
        let mut config = viewer_config();
        config.connection.auth_user = "view\\\"er".to_owned();
        config.connection.access_token = Secret::new("token-with-quote\\\"1234");
        config.connection.stream_path = "/sensitive".to_owned();
        for sink in [VideoSink::D3d11, VideoSink::Auto] {
            let launch = build_launch(&config, sink);
            let output = format!("{} {} {launch:?}", launch.raw(), launch.sanitized());
            for field in [
                "user-id",
                "user-pw",
                "token-with-quote",
                "192.168",
                "/sensitive",
            ] {
                assert!(!output.contains(field));
            }
        }
    }
}
