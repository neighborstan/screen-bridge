//! Окно остается открытым на все время показа. Распаковку и ожидание роли
//! выполняем вне потока интерфейса.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

use anyhow::{ensure, Context, Result};
use ipnet::Ipv4Net;
use native_windows_gui::{self as nwg, Event};

use crate::session::{Invitation, Role, Session};
use crate::{clipboard, runtime};
use screen_bridge_portable::{interfaces, Confirmation};

enum Update {
    Prepared,
    Preferred(Ipv4Net),
    HostReady(Invitation),
    ViewerReady,
    Confirm(Confirmation),
    Finished(Result<()>),
    Checked(Result<String>),
    Failed(String),
}

struct App {
    window: nwg::Window,
    notice: nwg::Notice,
    adapter: nwg::ComboBox<String>,
    networks: RefCell<Vec<(String, Ipv4Net)>>,
    address: nwg::TextInput,
    host_key: nwg::TextInput,
    viewer_key: nwg::TextInput,
    invitation: RefCell<Option<Invitation>>,
    copy: nwg::Button,
    paste: nwg::Button,
    host: nwg::Button,
    viewer: nwg::Button,
    check_host: nwg::Button,
    check_viewer: nwg::Button,
    stop: nwg::Button,
    status: nwg::Label,
    cancel: RefCell<Option<Sender<()>>>,
    cancel_check: RefCell<Option<Sender<()>>>,
    active: Cell<Option<Role>>,
    _labels: Vec<nwg::Label>,
    _heading: nwg::Font,
}

enum Request {
    Start(Session, Receiver<()>),
    Check(Session, Receiver<()>),
}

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
        // Диагностика Host доступна и во время показа. Завершаем оба
        // дочерних процесса до выхода, в том числе при закрытии окна.
        thread::scope(|scope| {
            let preferred = notify.clone();
            let shared = &runtime;
            scope.spawn(move || {
                if let Some(network) = shared.preferred_network() {
                    preferred(Update::Preferred(network));
                }
            });
            for request in requests {
                match request {
                    Request::Start(session, stop) => {
                        let runtime = &runtime;
                        let finished = notify.clone();
                        let progress = notify.clone();
                        let prompt = notify.clone();
                        scope.spawn(move || {
                            let ready = match session.role {
                                Role::Host => Update::HostReady(session.invitation()),
                                Role::Viewer => Update::ViewerReady,
                            };
                            let result = runtime.run(
                                session,
                                stop,
                                move |request| prompt(Update::Confirm(request)),
                                move || progress(ready),
                            );
                            finished(Update::Finished(result));
                        });
                    }
                    Request::Check(session, stop) => {
                        notify(Update::Checked(runtime.diagnose(session, stop)))
                    }
                }
            }
        });
    });

    let ui = Rc::clone(&app);
    let handler =
        nwg::full_bind_event_handler(&app.window.handle, move |event, _, control| match event {
            Event::OnWindowClose if control == ui.window.handle => {
                ui.cancel_check.take();
                ui.stop_session();
                nwg::stop_thread_dispatch();
            }
            Event::OnNotice if control == ui.notice.handle => {
                for update in updates.try_iter() {
                    ui.update(update);
                }
            }
            Event::OnButtonClick if control == ui.stop.handle => ui.stop_session(),
            Event::OnButtonClick if control == ui.copy.handle || control == ui.paste.handle => {
                let result = if control == ui.copy.handle {
                    ui.copy_invitation()
                } else {
                    ui.paste_invitation()
                };
                if let Err(error) = result {
                    ui.status.set_text(&error.to_string());
                }
            }
            Event::OnComboBoxDropdown if control == ui.adapter.handle => {
                if let Err(error) = ui.refresh_networks() {
                    ui.status.set_text(&error.to_string());
                }
            }
            Event::OnButtonClick
                if control == ui.check_host.handle || control == ui.check_viewer.handle =>
            {
                if let Err(error) = ui.start_check(&start, control == ui.check_host.handle) {
                    ui.status.set_text(&error.to_string());
                }
            }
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
            .size((690, 490))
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
            .position((24, 377))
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
        let copy = button(24, 218, 304, "Скопировать IP и ключ")?;
        let paste = button(362, 218, 304, "Вставить IP и ключ")?;
        let host = button(24, 268, 304, "Показать мой экран")?;
        let viewer = button(362, 268, 304, "Подключиться")?;
        let check_host = button(24, 318, 304, "Проверить Host")?;
        let check_viewer = button(362, 318, 304, "Проверить подключение")?;
        let stop = button(516, 421, 150, "Остановить")?;
        let mut status = nwg::Label::default();
        nwg::Label::builder()
            .parent(&window)
            .position((24, 414))
            .size((474, 66))
            .text("Подготовка ScreenBridge. Первый запуск может занять некоторое время.")
            .build(&mut status)?;
        Ok(Self {
            window,
            notice,
            adapter,
            networks: RefCell::new(networks),
            address,
            host_key,
            viewer_key,
            invitation: RefCell::new(None),
            copy,
            paste,
            host,
            viewer,
            check_host,
            check_viewer,
            stop,
            status,
            cancel: RefCell::new(None),
            cancel_check: RefCell::new(None),
            active: Cell::new(None),
            _labels: labels,
            _heading: heading,
        })
    }

    fn copy_invitation(&self) -> Result<()> {
        let invitation = self.invitation.borrow();
        let value = invitation.as_ref().context("Сначала запустите Host.")?;
        clipboard::write(&self.window, &value.text())?;
        self.status.set_text(if value.address.is_loopback() {
            "IP и ключ скопированы. Адрес 127.0.0.1 работает только на этом ПК."
        } else {
            "IP и ключ скопированы. Отправьте их только тому, кому показываете экран."
        });
        Ok(())
    }

    fn paste_invitation(&self) -> Result<()> {
        let text = clipboard::read(&self.window)?;
        let invitation = Invitation::parse(&text, &interfaces()?)?;
        self.address.set_text(&invitation.address.to_string());
        self.viewer_key.set_text(&invitation.key);
        self.status
            .set_text("IP и ключ вставлены. Проверьте адрес и нажмите Подключиться.");
        Ok(())
    }

    fn clear_invitation(&self) {
        self.invitation.take();
        self.copy.set_enabled(false);
        self.host_key.set_text("");
    }

    fn refresh_networks(&self) -> Result<()> {
        let networks = interfaces().context("Не удалось обновить список сетей")?;
        if *self.networks.borrow() != networks {
            let mut labels = vec!["Выберите домашнюю сеть".to_owned()];
            labels.extend(networks.iter().map(|(name, _)| name.clone()));
            self.networks.replace(networks);
            self.adapter.set_collection(labels);
            self.adapter.set_selection(Some(0));
        }
        Ok(())
    }

    fn parameters(&self, host: bool, checking: bool) -> Result<Session> {
        let current = interfaces()?;
        if host {
            let networks = self.networks.borrow();
            let selected = self
                .adapter
                .selection()
                .and_then(|i| i.checked_sub(1))
                .and_then(|i| networks.get(i))
                .context("Выберите сеть для показа экрана")?;
            ensure!(
                current.contains(selected),
                "Сеть изменилась. Снова выберите сеть для показа."
            );
            Session::host(selected.1)
        } else if checking {
            Session::viewer_check(&self.address.text(), &current)
        } else {
            Session::viewer(&self.address.text(), &self.viewer_key.text(), &current)
        }
    }

    fn start_check(&self, start: &Sender<Request>, host: bool) -> Result<()> {
        let session = self.parameters(host, true)?;
        let (cancel, stop) = mpsc::channel();
        start
            .send(Request::Check(session, stop))
            .map_err(|_| anyhow::anyhow!("Откройте ScreenBridge заново"))?;
        self.cancel_check.replace(Some(cancel));
        self.sync_controls();
        if host {
            self.check_host.set_text("Проверка Host...");
        } else {
            self.check_viewer.set_text("Проверка подключения...");
        }
        Ok(())
    }

    fn start_session(&self, start: &Sender<Request>, host: bool) -> Result<()> {
        let session = self.parameters(host, false)?;
        let role = session.role;
        if host {
            self.viewer_key.set_text("");
        }
        let lan = host && !session.address.is_loopback();
        let (cancel, stop) = mpsc::channel();
        start
            .send(Request::Start(session, stop))
            .map_err(|_| anyhow::anyhow!("Откройте ScreenBridge заново"))?;
        self.cancel.replace(Some(cancel));
        self.active.set(Some(role));
        self.sync_controls();
        self.status.set_text(if lan {
            "Проверка домашней сети и разрешения Windows. Показ еще не начался."
        } else if host {
            "Запуск Host..."
        } else {
            "Подключение к Host..."
        });
        Ok(())
    }

    fn sync_controls(&self) {
        let active = self.active.get();
        let checking = self.cancel_check.borrow().is_some();
        let idle = active.is_none() && !checking;
        self.host.set_enabled(idle);
        self.viewer.set_enabled(idle);
        self.check_host
            .set_enabled(!checking && active != Some(Role::Viewer));
        self.check_viewer.set_enabled(idle);
        self.stop.set_enabled(self.cancel.borrow().is_some());
        self.adapter.set_enabled(idle);
        self.paste.set_enabled(idle);
        self.address.set_enabled(idle);
        self.viewer_key.set_enabled(idle);
    }

    fn stop_session(&self) {
        if let Some(cancel) = self.cancel.take() {
            self.clear_invitation();
            let _ = cancel.send(());
            self.stop.set_enabled(false);
            self.status.set_text("Завершение сеанса...");
        }
    }

    fn update(&self, update: Update) {
        match update {
            Update::Preferred(preferred) => {
                if self.active.get().is_none()
                    && self.adapter.selection() == Some(0)
                    && self.cancel_check.borrow().is_none()
                {
                    if let Some(index) = self
                        .networks
                        .borrow()
                        .iter()
                        .position(|(_, network)| *network == preferred)
                    {
                        self.adapter.set_selection(Some(index + 1));
                    }
                }
            }
            Update::Prepared => {
                self.sync_controls();
                self.status.set_text("Запустите Host на компьютере с экраном. На втором ПК вставьте IP и ключ или введите их вручную.");
            }
            Update::Confirm(request) => {
                if self.cancel.borrow().is_some() {
                    request.show(&self.window);
                }
            }
            Update::HostReady(invitation) if self.cancel.borrow().is_some() => {
                self.host_key.set_text(&invitation.key);
                self.invitation.replace(Some(invitation));
                self.copy.set_enabled(true);
                self.status
                    .set_text("Host принимает подключения. Скопируйте IP и ключ для Viewer.");
            }
            Update::ViewerReady if self.cancel.borrow().is_some() => {
                self.status
                    .set_text("Viewer запущен. Видео откроется в отдельном окне.");
            }
            Update::HostReady(_) | Update::ViewerReady => {}
            Update::Finished(result) => {
                let stopped = self.cancel.take().is_none();
                self.clear_invitation();
                self.active.set(None);
                self.sync_controls();
                match result {
                    _ if stopped => self.status.set_text("Сеанс завершен."),
                    Ok(()) => self.status.set_text("Сеанс завершен."),
                    Err(error) if error.is::<screen_bridge_core::diagnostics::Finding>() => {
                        self.status.set_text(
                            "Показ не начался. Проверьте домашнюю сеть и повторите запуск.",
                        );
                        crate::check::show(&self.window, Err(error), false);
                    }
                    Err(error) => self.status.set_text(&error.to_string()),
                }
            }
            Update::Checked(report) => {
                self.cancel_check.take();
                self.check_host.set_text("Проверить Host");
                self.check_viewer.set_text("Проверить подключение");
                self.sync_controls();
                crate::check::show(&self.window, report, self.active.get() == Some(Role::Host));
            }
            Update::Failed(message) => {
                self.status.set_text("Не удалось подготовить ScreenBridge.");
                nwg::modal_error_message(&self.window, "ScreenBridge", &message);
            }
        }
    }
}
