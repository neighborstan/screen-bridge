//! Общий запуск проверки из окна portable и из ярлыка установки.

use std::env;
use std::io::{Read, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use native_windows_gui as nwg;
use screen_bridge_core::diagnostics::Report;

pub(crate) fn run(
    mut command: Command,
    config: &Path,
    session: Option<&str>,
    cancelled: impl Fn() -> bool,
) -> Result<String> {
    let deadline = Instant::now() + Duration::from_secs(22);
    let mut child = command
        .args(["--diagnose", "--config"])
        .arg(config)
        .creation_flags(0x0800_0000)
        .stdin(if session.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("Windows не удалось запустить проверку. Проверьте комплект приложения")?;

    let result = (|| {
        if let Some(text) = session {
            let input = child.stdin.as_mut().context("Нет канала настроек")?;
            input.write_all(text.as_bytes())?;
            input.write_all(&[0])?;
        }
        let output = child.stdout.take().context("Нет канала результата")?;
        let (send, receive) = mpsc::channel();
        thread::spawn(move || {
            let mut text = String::new();
            if output.take(64 * 1024).read_to_string(&mut text).is_ok() {
                let _ = send.send(text);
            }
        });
        while child.try_wait()?.is_none() {
            if cancelled() {
                bail!("Проверка отменена.");
            }
            if Instant::now() >= deadline {
                bail!("Проверка не завершилась вовремя. Повторите ее после проверки сети.");
            }
            thread::sleep(Duration::from_millis(50));
        }
        let status = child.wait()?;
        let text = receive
            .recv_timeout(Duration::from_secs(1))
            .unwrap_or_default();
        let body = Report::from_output(&text).context(
            "Проверка не выдала отчет. Проверьте комплект приложения и библиотеки Visual C++ x64.",
        )?;
        let report = body.lines().collect::<Vec<_>>().join("\n\n");
        if !status.success() {
            bail!("{report}");
        }
        Ok(report)
    })();
    if result.is_err() && !matches!(child.try_wait(), Ok(Some(_))) {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

pub(crate) fn show(parent: &nwg::Window, result: Result<String>, sharing: bool) {
    let title = "ScreenBridge - Проверка подключения";
    let (mut text, mut icon) = match result {
        Ok(report) => (report, nwg::MessageIcons::Info),
        Err(error) => (error.to_string(), nwg::MessageIcons::Error),
    };
    let profile = text
        .lines()
        .any(|line| line.starts_with("[PROFILE_PUBLIC]") || line.starts_with("[PROFILE_UNKNOWN]"));
    if sharing {
        text.insert_str(
            0,
            "Показ продолжается. Для остановки закройте отчет и нажмите Остановить.\n\n",
        );
    }
    if profile && icon == nwg::MessageIcons::Info {
        icon = nwg::MessageIcons::Warning;
    }
    let buttons = if profile {
        text.push_str("\n\nОткрыть параметры сети Windows?");
        nwg::MessageButtons::YesNo
    } else {
        nwg::MessageButtons::Ok
    };
    let params = nwg::MessageParams {
        title,
        content: &text,
        buttons,
        icons: icon,
    };
    let answer = nwg::modal_message(parent, &params);
    if profile && answer == nwg::MessageChoice::Yes && open_network_settings().is_err() {
        nwg::error_message(
            title,
            "Откройте раздел Сеть и Интернет в параметрах Windows.",
        );
    }
}

fn open_network_settings() -> Result<()> {
    let windows = PathBuf::from(env::var_os("SystemRoot").context("Не найден Windows")?);
    anyhow::ensure!(windows.is_absolute(), "Не найден каталог Windows");
    Command::new(windows.join("explorer.exe"))
        .arg("ms-settings:network-status")
        .spawn()?;
    Ok(())
}
