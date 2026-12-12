//! Независимая от GStreamer проверка установленной версии.
#![windows_subsystem = "windows"]

mod check;
mod host_settings;

use std::env;
use std::path::PathBuf;
use std::process::Command;
use std::rc::Rc;
use std::sync::mpsc;
use std::thread;

use anyhow::{ensure, Context, Result};
use ipnet::Ipv4Net;
use native_windows_gui as nwg;
use screen_bridge_portable::{authorize, interfaces, Confirmation};

enum Request {
    Check(&'static str),
    Setup(Ipv4Net),
}

enum Update {
    Confirm(Confirmation),
    Done(Result<String>),
}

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
        .size((510, 265))
        .center(true)
        .flags(nwg::WindowFlags::WINDOW | nwg::WindowFlags::MINIMIZE_BOX)
        .build(&mut window)?;
    let mut status = nwg::Label::default();
    let help = "Host проверит сеть без показа экрана. Viewer проверит адрес из viewer.toml без передачи ключа.";
    nwg::Label::builder()
        .parent(&window)
        .position((20, 17))
        .size((470, 60))
        .text(help)
        .build(&mut status)?;
    let button = |x, name| -> Result<_> {
        let mut button = nwg::Button::default();
        nwg::Button::builder()
            .parent(&window)
            .position((x, 89))
            .size((224, 42))
            .text(name)
            .build(&mut button)?;
        Ok(button)
    };
    let host = button(20, "Проверить Host")?;
    let viewer = button(266, "Проверить Viewer")?;
    let mut adapter = nwg::ComboBox::default();
    let mut choices = vec!["Выберите домашнюю сеть для Host".to_string()];
    let networks = interfaces()
        .unwrap_or_default()
        .into_iter()
        .filter(|(_, net)| !net.addr().is_loopback())
        .collect::<Vec<_>>();
    choices.extend(networks.iter().map(|(name, _)| name.clone()));
    nwg::ComboBox::builder()
        .parent(&window)
        .position((20, 153))
        .size((470, 200))
        .collection(choices)
        .selected_index(Some(usize::from(networks.len() == 1)))
        .build(&mut adapter)?;
    let mut setup = nwg::Button::default();
    nwg::Button::builder()
        .parent(&window)
        .position((20, 197))
        .size((470, 42))
        .text("Настроить Host для домашней сети")
        .build(&mut setup)?;
    let notice = nwg::Notice::create(&window)?;
    let signal = notice.sender();
    let (start, requests) = mpsc::channel::<Request>();
    let (send, results) = mpsc::channel();
    let worker = thread::spawn(move || {
        while let Ok(request) = requests.recv() {
            let cancelled = || matches!(requests.try_recv(), Err(mpsc::TryRecvError::Disconnected));
            let result = installed(
                request,
                |confirmation| {
                    if send.send(Update::Confirm(confirmation)).is_ok() {
                        signal.notice();
                    }
                },
                cancelled,
            );
            if send.send(Update::Done(result)).is_err() {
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
            nwg::Event::OnButtonClick
                if control == host.handle
                    || control == viewer.handle
                    || control == setup.handle =>
            {
                let request = if control == setup.handle {
                    let Some((_, network)) = adapter
                        .selection()
                        .and_then(|i| i.checked_sub(1))
                        .and_then(|i| networks.get(i))
                    else {
                        status.set_text(
                            "Выберите сеть Host. Если сеть изменилась, откройте это окно заново.",
                        );
                        return;
                    };
                    Request::Setup(*network)
                } else if control == host.handle {
                    Request::Check("host")
                } else {
                    Request::Check("viewer")
                };
                host.set_enabled(false);
                viewer.set_enabled(false);
                setup.set_enabled(false);
                adapter.set_enabled(false);
                status.set_text("Идет проверка сети и настроек. Показ экрана не запущен.");
                let _ = start.send(request);
            }
            nwg::Event::OnNotice if control == notice.handle => {
                for update in results.try_iter() {
                    let result = match update {
                        Update::Confirm(question) => {
                            question.show(&ui);
                            continue;
                        }
                        Update::Done(result) => result,
                    };
                    status.set_text(help);
                    host.set_enabled(true);
                    viewer.set_enabled(true);
                    setup.set_enabled(true);
                    adapter.set_enabled(true);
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

fn installed(
    request: Request,
    prompt: impl FnOnce(Confirmation),
    cancelled: impl Fn() -> bool,
) -> Result<String> {
    let role = match request {
        Request::Check(role) => role,
        Request::Setup(_) => "host",
    };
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
    if let Request::Setup(network) = request {
        let change = host_settings::plan(&config, network)?;
        let summary = change.changed().then(|| change.summary());
        let approved = authorize(
            &program,
            network,
            change.port(),
            change.subnet(),
            summary,
            prompt,
            &cancelled,
        )?;
        let mut message = format!("Настройки Host проверены. Запустите ScreenBridge Host и проверьте подключение с Viewer к {}:{}.", network.addr(), change.port());
        if change.changed() {
            ensure!(!cancelled(), "Окно закрыто. Настройки Host не изменены.");
            ensure!(
                screen_bridge_core::windows_network::private_network(network.addr())? == approved,
                "Сеть изменилась. Повторите настройку Host."
            );
            let backup = change
                .apply()
                .map_err(|error| anyhow::anyhow!("Проверьте разрешение Windows. {error}"))?;
            message.push_str(&format!(
                "\n\nИсходный файл сохранен в {}",
                backup.display()
            ));
        }
        return Ok(message);
    }
    let windows = PathBuf::from(env::var_os("SystemRoot").context("Не найден Windows")?);
    let mut command = Command::new(program);
    command.current_dir(config_dir).env(
        "PATH",
        env::join_paths([bin, windows.join("System32"), windows])?,
    );
    check::run(command, &config, None, cancelled)
}
