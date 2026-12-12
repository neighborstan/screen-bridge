//! Запуск роли без консоли. Закрытие входного канала означает конец сеанса.

use std::env;
use std::io::{BufRead, BufReader, Write};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{bail, ensure, Context, Result};
use screen_bridge_core::net::Subnet;
use screen_bridge_portable::{authorize, Confirmation};

use crate::session::{Role, Session};

mod preference;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub(crate) struct Runtime {
    root: crate::bundle::Prepared,
    data: PathBuf,
}

pub(crate) fn prepare() -> Result<Runtime> {
    ensure!(
        !crate::PAYLOAD.is_empty(),
        "Запустите ScreenBridge.exe из dist. Для сборки используйте scripts/build-portable.ps1"
    );
    let data =
        PathBuf::from(env::var_os("LOCALAPPDATA").context("Не найден каталог LocalAppData")?)
            .join("ScreenBridge")
            .join("Portable");
    let root = crate::bundle::prepare(crate::PAYLOAD, &data.join("runtime"))?;
    Ok(Runtime { root, data })
}

impl Runtime {
    pub(crate) fn preferred_network(&self) -> Option<ipnet::Ipv4Net> {
        preference::load(&self.data)
    }

    fn command(&self, role: Role) -> Result<Command> {
        self.root.verify_layout()?;
        let bin = self.root.as_ref().join("bin");
        let mut cmd = Command::new(bin.join(role.file_name()));
        // Сканер плагинов находится в libexec. Его дочернему процессу нужен
        // каталог bin с DLL из того же комплекта, даже на ПК без GStreamer.
        let windows =
            PathBuf::from(env::var_os("SystemRoot").context("Не найден каталог Windows")?);
        let path = env::join_paths([bin, windows.join("System32"), windows])?;
        for (key, _) in env::vars_os() {
            let name = key.to_string_lossy().to_ascii_uppercase();
            if name.starts_with("GST_")
                || name.starts_with("GSTREAMER_")
                || name.starts_with("GIO_")
            {
                cmd.env_remove(key);
            }
        }
        cmd.current_dir(&self.data)
            .creation_flags(CREATE_NO_WINDOW)
            .env("PATH", path)
            .env("GST_REGISTRY_1_0", self.data.join("registry.bin"));
        Ok(cmd)
    }

    /// Проверка готового EXE без открытия экрана и сетевых подключений.
    pub(crate) fn check(&self) -> Result<()> {
        for role in [Role::Host, Role::Viewer] {
            let output = self.command(role)?.arg("--version").output()?;
            ensure!(
                output.status.success(),
                "Не запустился {}",
                role.file_name()
            );
        }
        Ok(())
    }

    pub(crate) fn diagnose(&self, session: Session, stop: Receiver<()>) -> Result<String> {
        crate::check::run(
            self.command(session.role)?,
            std::path::Path::new("-"),
            Some(&session.config()),
            || !matches!(stop.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)),
        )
    }

    pub(crate) fn run(
        &self,
        session: Session,
        stop: Receiver<()>,
        prompt: impl FnOnce(Confirmation),
        ready: impl FnOnce() + Send + 'static,
    ) -> Result<()> {
        let mut command = self.command(session.role)?;
        let mut preference = None;
        if session.role == Role::Host && !session.address.is_loopback() {
            let cancelled =
                || !matches!(stop.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty));
            let network = authorize(
                std::path::Path::new(command.get_program()),
                session.network,
                screen_bridge_core::config::ServerConfig::default().port,
                &Subnet::V4(session.network.trunc()),
                None,
                prompt,
                cancelled,
            )?;
            if cancelled() {
                return Ok(());
            }
            self.root.verify_layout()?;
            preference = Some((
                self.data.clone(),
                preference::fingerprint(session.network, &network.id),
            ));
            command
                .env("SCREENBRIDGE_HOME_NETWORK", network.id)
                .env("SCREENBRIDGE_HOME_ADAPTER", network.alias)
                .env("SCREENBRIDGE_HOME_PREFIX", network.prefix.to_string());
        }
        let mut child = command
            .args(["--config", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("Windows не удалось запустить выбранную роль")?;
        let output = child.stdout.take().context("Нет канала состояния")?;
        let errors = child.stderr.take().context("Нет канала ошибок")?;
        let progress = thread::spawn(move || {
            let mut ready = Some(ready);
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                if matches!(
                    line.as_str(),
                    "ScreenBridge host is ready." | "ScreenBridge viewer is running."
                ) {
                    if let Some(notify) = ready.take() {
                        notify();
                        // Запоминаем только сеть, в которой Host действительно
                        // запустился. Сбой сохранения не прерывает показ.
                        if let Some((dir, digest)) = preference.take() {
                            let _ = preference::save(&dir, &digest);
                        }
                    }
                }
            }
        });
        let failure = thread::spawn(move || {
            let mut reason = None;
            for line in BufReader::new(errors).lines().map_while(Result::ok) {
                reason = reason.or_else(|| explanation(&line));
            }
            reason
        });

        let result = supervise(&mut child, &session.config(), stop);
        if result.is_err() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = progress.join();
        let reason = failure.join().ok().flatten();
        if !result? {
            bail!(
                "{}",
                reason
                    .unwrap_or("Не удалось запустить сеанс. Проверьте сеть и журнал ScreenBridge.")
            );
        }
        Ok(())
    }
}

fn supervise(child: &mut Child, config: &str, stop: Receiver<()>) -> Result<bool> {
    let input = child.stdin.as_mut().context("Нет канала настроек")?;
    input.write_all(format!("{config}\0").as_bytes())?;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status.success());
        }
        if stop.recv_timeout(Duration::from_millis(100)) != Err(RecvTimeoutError::Timeout) {
            drop(child.stdin.take());
            let deadline = Instant::now() + Duration::from_secs(3);
            while child.try_wait()?.is_none() {
                if Instant::now() >= deadline {
                    child.kill()?;
                    child.wait()?;
                    break;
                }
                thread::sleep(Duration::from_millis(50));
            }
            return Ok(true);
        }
    }
}

// Не пересылаем в окно необработанный вывод сторонних библиотек.
fn explanation(line: &str) -> Option<&'static str> {
    if line.contains("[NETWORK_CHANGED]") {
        Some("Показ остановлен. Windows не подтвердила прежнюю частную сеть. Выберите сеть заново.")
    } else if line.contains("RTSP authentication") {
        Some("Host отклонил ключ. Введите ключ текущего сеанса.")
    } else if line.contains("[TCP_REFUSED]") {
        Some("Получен отказ. Запустите Host и сверьте адрес. Кнопка проверки работает без ключа.")
    } else if line.contains("[TCP_TIMEOUT]") {
        Some("Нет ответа. Сверьте адрес и сеть обоих ПК. На ПК с экраном нажмите Проверить Host.")
    } else if line.contains("[TCP_UNREACHABLE]") {
        Some("Нет маршрута до Host. Проверьте Wi-Fi, Ethernet и выбранный адаптер.")
    } else if line.contains("не удалось подключиться к RTSP host по TCP") {
        Some("Нет связи с Host. Нажмите Проверить подключение в разделе Viewer.")
    } else if line.contains("не удалось настроить logging") {
        Some("Не удалось открыть журнал ScreenBridge. Проверьте доступ к папке logs.")
    } else if line.contains("не удалось запустить RTSP server") {
        Some("Не удалось открыть порт 8554. Проверьте сеть и закройте другие копии Host.")
    } else if line.contains("GStreamer playback") {
        Some("Не удалось открыть видео. Проверьте доступ и состояние Host.")
    } else {
        None
    }
}
