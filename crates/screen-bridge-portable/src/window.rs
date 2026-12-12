//! Окно остается открытым на все время показа. Распаковку и ожидание роли
//! выполняем вне потока интерфейса.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

use anyhow::{ensure, Context, Result};
use ipnet::Ipv4Net;
use native_windows_gui::{self as nwg, Event};

use crate::runtime;
use crate::session::{interfaces, Role, Session};

enum Update {
    Prepared,
    Started(Role),
    Finished(Result<()>),
    Failed(String),
}

struct App {
    window: nwg::Window,
    notice: nwg::Notice,
    adapter: nwg::ComboBox<String>,
    networks: Vec<(String, Ipv4Net)>,
    address: nwg::TextInput,
    host_key: nwg::TextInput,
    viewer_key: nwg::TextInput,
    host: nwg::Button,
    viewer: nwg::Button,
    stop: nwg::Button,
    status: nwg::Label,
    cancel: RefCell<Option<Sender<()>>>,
    _labels: Vec<nwg::Label>,
    _heading: nwg::Font,
}

type Request = (Session, Receiver<()>);

pub(crate) fn run() -> Result<()> {
    nwg::init()?;
    let app = Rc::new(App::build()?);
    let (start, requests) = mpsc::channel::<Request>();
    let (report, updates) = mpsc::channel();
    let signal = app.notice.sender();
    let worker = thread::spawn(move || {
        let notify = move |event| {
            if report.send(event).is_ok() {
                signal.notice();
            }
        };
        let runtime = match runtime::prepare() {
            Ok(runtime) => runtime,
            Err(error) => return notify(Update::Failed(format!("{error:#}"))),
        };
        notify(Update::Prepared);
        for (session, stop) in requests {
            let role = session.role;
            let progress = notify.clone();
            let result = runtime.run(session, stop, move || progress(Update::Started(role)));
            notify(Update::Finished(result));
        }
    });

    let ui = Rc::clone(&app);
    let handler =
        nwg::full_bind_event_handler(&app.window.handle, move |event, _, control| match event {
            Event::OnWindowClose if control == ui.window.handle => {
                ui.stop_session();
                nwg::stop_thread_dispatch();
            }
            Event::OnNotice if control == ui.notice.handle => {
                for update in updates.try_iter() {
                    ui.update(update);
                }
            }
            Event::OnButtonClick if control == ui.stop.handle => ui.stop_session(),
            Event::OnButtonClick if control == ui.host.handle || control == ui.viewer.handle => {
                if let Err(error) = ui.start_session(&start, control == ui.host.handle) {
                    ui.status.set_text(&error.to_string());
                }
            }
            _ => {}
        });
    app.window.set_visible(true);
    nwg::dispatch_thread_events();
    nwg::unbind_event_handler(&handler);
    worker
        .join()
        .map_err(|_| anyhow::anyhow!("Ошибка рабочего потока"))?;
    Ok(())
}

impl App {
    fn build() -> Result<Self> {
        let mut font = nwg::Font::default();
        nwg::Font::builder()
            .family("Segoe UI")
            .size_absolute(16)
            .build(&mut font)?;
        nwg::Font::set_global_default(Some(font));
        let mut heading = nwg::Font::default();
        nwg::Font::builder()
            .family("Segoe UI")
            .size_absolute(21)
            .weight(600)
            .build(&mut heading)?;

        let mut window = nwg::Window::default();
        nwg::Window::builder()
            .title("ScreenBridge")
            .flags(nwg::WindowFlags::WINDOW | nwg::WindowFlags::MINIMIZE_BOX)
            .size((690, 390))
            .center(true)
            .build(&mut window)?;
        let notice = nwg::Notice::create(&window)?;
        let mut labels = Vec::new();
        for (x, y, text) in [
            (24, 20, "Host   /   Показать экран"),
            (362, 20, "Viewer   /   Смотреть экран"),
            (24, 70, "Адрес этого ПК и сеть"),
            (362, 70, "Адрес из окна Host"),
            (24, 140, "Ключ текущего сеанса"),
            (362, 140, "Ключ из окна Host"),
        ] {
            let mut label = nwg::Label::default();
            nwg::Label::builder()
                .parent(&window)
                .position((x, y))
                .size((305, 30))
                .font((y == 20).then_some(&heading))
                .text(text)
                .build(&mut label)?;
            labels.push(label);
        }
        let mut warning = nwg::Label::default();
        nwg::Label::builder()
            .parent(&window)
            .position((24, 277))
            .size((640, 24))
            .text("Только для доверенной сети. Экран и ключ передаются без шифрования.")
            .build(&mut warning)?;
        labels.push(warning);

        let networks = interfaces().context("Не удалось прочитать список сетей")?;
        let mut adapter = nwg::ComboBox::default();
        let mut choices = vec!["Выберите домашнюю сеть".to_owned()];
        choices.extend(networks.iter().map(|(name, _)| name.clone()));
        // При нескольких сетях нельзя угадать, в какой из них разрешен показ.
        let selected = usize::from(networks.len() == 2);
        nwg::ComboBox::builder()
            .parent(&window)
            .position((24, 98))
            .size((304, 200))
            .collection(choices)
            .selected_index(Some(selected))
            .build(&mut adapter)?;
        let input = |x, y, hint, readonly| -> Result<_> {
            let mut field = nwg::TextInput::default();
            nwg::TextInput::builder()
                .parent(&window)
                .position((x, y))
                .size((304, 30))
                .placeholder_text(Some(hint))
                .readonly(readonly)
                .limit(64)
                .build(&mut field)?;
            Ok(field)
        };
        let address = input(362, 98, "IPv4 компьютера с экраном", false)?;
        let host_key = input(24, 168, "Появится после запуска Host", true)?;
        let viewer_key = input(362, 168, "XXXX-XXXX-XXXX-XXXX", false)?;
        viewer_key.set_password_char(Some('*'));
        let button = |x, y, width, text| -> Result<_> {
            let mut button = nwg::Button::default();
            nwg::Button::builder()
                .parent(&window)
                .position((x, y))
                .size((width, 40))
                .text(text)
                .enabled(false)
                .build(&mut button)?;
            Ok(button)
        };
        let host = button(24, 218, 304, "Показать мой экран")?;
        let viewer = button(362, 218, 304, "Подключиться")?;
        let stop = button(516, 321, 150, "Остановить")?;
        let mut status = nwg::Label::default();
        nwg::Label::builder()
            .parent(&window)
            .position((24, 314))
            .size((474, 66))
            .text("Подготовка ScreenBridge. Первый запуск может занять некоторое время.")
            .build(&mut status)?;
        Ok(Self {
            window,
            notice,
            adapter,
            networks,
            address,
            host_key,
            viewer_key,
            host,
            viewer,
            stop,
            status,
            cancel: RefCell::new(None),
            _labels: labels,
            _heading: heading,
        })
    }

    fn start_session(&self, start: &Sender<Request>, host: bool) -> Result<()> {
        let current = interfaces()?;
        let session = if host {
            let selected = self
                .adapter
                .selection()
                .and_then(|i| i.checked_sub(1))
                .and_then(|i| self.networks.get(i))
                .context("Выберите сеть для показа экрана")?;
            ensure!(
                current.contains(selected),
                "Сеть изменилась. Откройте ScreenBridge заново"
            );
            Session::host(selected.1)?
        } else {
            Session::viewer(&self.address.text(), &self.viewer_key.text(), &current)?
        };
        if host {
            self.viewer_key.set_text("");
        }
        let key = host.then(|| session.display_key());
        let (cancel, stop) = mpsc::channel();
        start
            .send((session, stop))
            .map_err(|_| anyhow::anyhow!("Откройте ScreenBridge заново"))?;
        self.cancel.replace(Some(cancel));
        self.set_active(true);
        if let Some(key) = key {
            self.host_key.set_text(&key);
        }
        self.status.set_text(if host {
            "Запуск Host..."
        } else {
            "Подключение к Host..."
        });
        Ok(())
    }

    fn set_active(&self, active: bool) {
        self.host.set_enabled(!active);
        self.viewer.set_enabled(!active);
        self.stop.set_enabled(active);
        self.adapter.set_enabled(!active);
        self.address.set_enabled(!active);
        self.viewer_key.set_enabled(!active);
    }

    fn stop_session(&self) {
        if let Some(cancel) = self.cancel.take() {
            let _ = cancel.send(());
            self.stop.set_enabled(false);
            self.status.set_text("Завершение сеанса...");
        }
    }

    fn update(&self, update: Update) {
        match update {
            Update::Prepared => {
                self.set_active(false);
                self.status.set_text("Откройте Host на компьютере с экраном, затем введите его адрес и ключ в Viewer.");
            }
            Update::Started(role) if self.cancel.borrow().is_some() => {
                self.status.set_text(match role {
                    Role::Host => "Host принимает подключения. Чтобы прекратить показ, нажмите Остановить или закройте окно.",
                    Role::Viewer => "Viewer запущен. Видео откроется в отдельном окне.",
                });
            }
            Update::Started(_) => {}
            Update::Finished(result) => {
                self.cancel.take();
                self.host_key.set_text("");
                self.set_active(false);
                match result {
                    Ok(()) => self.status.set_text("Сеанс завершен."),
                    Err(error) => self.status.set_text(&error.to_string()),
                }
            }
            Update::Failed(message) => {
                self.status.set_text("Не удалось подготовить ScreenBridge.");
                nwg::modal_error_message(&self.window, "ScreenBridge", &message);
            }
        }
    }
}
