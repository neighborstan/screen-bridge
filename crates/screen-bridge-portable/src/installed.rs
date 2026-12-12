//! Независимая от GStreamer проверка установленной версии.
#![windows_subsystem = "windows"]

mod check;

use std::env;
use std::path::PathBuf;
use std::process::Command;
use std::rc::Rc;
use std::sync::mpsc;
use std::thread;

use anyhow::{ensure, Context, Result};
use native_windows_gui as nwg;

fn main() {
    if let Err(error) = run() {
        nwg::error_message("ScreenBridge", &error.to_string());
    }
}

fn run() -> Result<()> {
    nwg::init()?;
    nwg::Font::set_global_family("Segoe UI")?;
    let mut window = nwg::Window::default();
    nwg::Window::builder()
        .title("ScreenBridge - Проверить подключение")
        .size((464, 154))
        .center(true)
        .flags(nwg::WindowFlags::WINDOW | nwg::WindowFlags::MINIMIZE_BOX)
        .build(&mut window)?;
    let mut status = nwg::Label::default();
    let help = "Host проверит сеть без показа экрана. Viewer проверит адрес из viewer.toml без передачи ключа.";
    nwg::Label::builder()
        .parent(&window)
        .position((20, 17))
        .size((424, 60))
        .text(help)
        .build(&mut status)?;
    let button = |x, name| -> Result<_> {
        let mut button = nwg::Button::default();
        nwg::Button::builder()
            .parent(&window)
            .position((x, 89))
            .size((204, 42))
            .text(name)
            .build(&mut button)?;
        Ok(button)
    };
    let host = button(20, "Проверить Host")?;
    let viewer = button(240, "Проверить Viewer")?;
    let notice = nwg::Notice::create(&window)?;
    let signal = notice.sender();
    let (start, requests) = mpsc::channel::<&'static str>();
    let (send, results) = mpsc::channel();
    let worker = thread::spawn(move || {
        while let Ok(role) = requests.recv() {
            let result = installed(role, || {
                matches!(requests.try_recv(), Err(mpsc::TryRecvError::Disconnected))
            });
            if send.send(result).is_err() {
                break;
            }
            signal.notice();
        }
    });
    let window = Rc::new(window);
    let ui = Rc::clone(&window);
    let handler =
        nwg::full_bind_event_handler(&window.handle, move |event, _, control| match event {
            nwg::Event::OnWindowClose => nwg::stop_thread_dispatch(),
            nwg::Event::OnButtonClick if control == host.handle || control == viewer.handle => {
                host.set_enabled(false);
                viewer.set_enabled(false);
                status.set_text("Идет проверка. Чтобы отменить ее, закройте окно.");
                let _ = start.send(if control == host.handle {
                    "host"
                } else {
                    "viewer"
                });
            }
            nwg::Event::OnNotice if control == notice.handle => {
                if let Ok(result) = results.try_recv() {
                    status.set_text(help);
                    host.set_enabled(true);
                    viewer.set_enabled(true);
                    check::show(&ui, result, false);
                }
            }
            _ => {}
        });
    window.set_visible(true);
    nwg::dispatch_thread_events();
    nwg::unbind_event_handler(&handler);
    worker
        .join()
        .map_err(|_| anyhow::anyhow!("Ошибка потока диагностики"))
}

fn installed(role: &str, cancelled: impl Fn() -> bool) -> Result<String> {
    let exe = env::current_exe()?;
    let root = exe.parent().context("Не найден каталог установки")?;
    let bin = root.join("bin");
    let program = bin.join(format!("screen-bridge-{role}.exe"));
    let config_dir = PathBuf::from(env::var_os("APPDATA").context("Не найден каталог AppData")?)
        .join("ScreenBridge");
    let config = config_dir.join(format!("{role}.toml"));
    ensure!(
        config.is_file(),
        "Не найден {role}.toml. Откройте ScreenBridge Config и проверьте настройки."
    );
    ensure!(
        program.is_file()
            && bin.join("vcruntime140.dll").is_file()
            && bin.join("vcruntime140_1.dll").is_file()
            && bin.join("msvcp140.dll").is_file()
            && bin.join("gstreamer-1.0-0.dll").is_file()
            && root.join("lib/gstreamer-1.0").is_dir()
            && root
                .join("libexec/gstreamer-1.0/gst-plugin-scanner.exe")
                .is_file(),
        "Комплект {role} неполный. Повторите установку ScreenBridge."
    );
    let windows = PathBuf::from(env::var_os("SystemRoot").context("Не найден Windows")?);
    let mut command = Command::new(program);
    command.current_dir(config_dir).env(
        "PATH",
        env::join_paths([bin, windows.join("System32"), windows])?,
    );
    check::run(command, &config, None, cancelled)
}
