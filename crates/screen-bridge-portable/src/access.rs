//! Узкое разрешение для домашнего Host. Только системная утилита Windows
//! получает повышение. Она не исполняет скрипт и не открывает файл настроек.

use std::fs::{self, File};
use std::net::Ipv4Addr;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::process::CommandExt;
use std::path::{Component, Path, PathBuf, Prefix};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{bail, ensure, Context, Result};
use ipnet::Ipv4Net;
use screen_bridge_core::net::Subnet;
use screen_bridge_core::windows_network::{self, HomeAccess, NetworkIdentity, Permission};
use sha2::{Digest, Sha256};

use crate::{is_home_network, Confirmation};

const NETWORK_CHANGED: &str = "Сеть изменилась. Выберите домашнюю сеть заново.";

/// Перед показом или сохранением настроек проверяет выбранную сеть и
/// разрешение. Запрашивает согласие только при изменениях или избыточных правах.
/// Возвращает идентификатор сети для контроля во время сеанса.
pub fn authorize(
    program: &Path,
    network: Ipv4Net,
    port: u16,
    subnet: &Subnet,
    settings: Option<String>,
    prompt: impl FnOnce(Confirmation),
    cancelled: impl Fn() -> bool,
) -> Result<NetworkIdentity> {
    let scope = Scope::new(program, network, port, subnet)?;
    let inspect = || -> Result<HomeAccess> {
        ensure!(!cancelled(), "Подготовка остановлена.");
        let state =
            windows_network::home_access(network.addr(), port, program, subnet, &scope.label)?;
        ensure!(
            state.network.prefix == network.prefix_len(),
            NETWORK_CHANGED
        );
        ensure!(!cancelled(), "Подготовка остановлена.");
        Ok(state)
    };
    let grant = || -> Result<()> {
        ensure!(!cancelled(), "Подготовка остановлена.");
        verify_path(program)?;
        add_rule(&scope, &cancelled)
    };
    authorize_with(&scope, settings, prompt, inspect, grant, || {
        let local = std::env::var_os("LOCALAPPDATA").context("Не найден каталог LocalAppData.")?;
        let dir = PathBuf::from(local).join("ScreenBridge");
        ensure!(dir.is_absolute(), "Не найден каталог LocalAppData.");
        fs::create_dir_all(&dir)?;
        lock_setup(program, &dir)
    })
}

fn authorize_with<G>(
    scope: &Scope,
    settings: Option<String>,
    prompt: impl FnOnce(Confirmation),
    inspect: impl Fn() -> Result<HomeAccess>,
    grant: impl FnOnce() -> Result<()>,
    lock: impl FnOnce() -> Result<G>,
) -> Result<NetworkIdentity> {
    let initial = inspect()?;
    if initial.permission == Permission::Allowed && settings.is_none() {
        return Ok(initial.network);
    }
    Confirmation::request(scope.summary(&initial, settings.as_deref()), prompt)?;
    // Два окна могут одновременно показать запрос. Только одно проходит
    // повторную проверку и запрос UAC до чтения итоговых правил.
    let _guard = lock()?;
    let current = inspect()?;
    ensure!(current.network == initial.network, NETWORK_CHANGED);
    if current.permission == Permission::Allowed
        || (initial.permission == Permission::Broad && current.permission == Permission::Broad)
    {
        return Ok(current.network);
    }
    ensure!(
        initial.permission == Permission::Missing && current.permission == Permission::Missing,
        "Правила Windows изменились. Повторите проверку Host."
    );
    grant()?;
    let recheck = || -> Result<HomeAccess> {
        let state = inspect()
            .context("Windows приняла запрос, но повторная проверка не удалась. Проверьте Host.")?;
        ensure!(state.network == initial.network, NETWORK_CHANGED);
        Ok(state)
    };
    let mut after = recheck()?;
    // Изменение может появиться в ActiveStore с задержкой. Повторяем только чтение.
    if after.permission == Permission::Missing {
        std::thread::sleep(Duration::from_millis(350));
        after = recheck()?;
    }
    ensure!(
        after.permission == Permission::Allowed,
        "Windows не подтвердила действие правила. Повторите проверку Host."
    );
    Ok(after.network)
}

struct Scope {
    path: String,
    ip: Ipv4Addr,
    port: u16,
    remote: Ipv4Net,
    label: String,
}

impl Scope {
    fn new(program: &Path, network: Ipv4Net, port: u16, subnet: &Subnet) -> Result<Self> {
        let Subnet::V4(remote) = subnet else {
            bail!("Укажите конкретную домашнюю подсеть.");
        };
        let ip = network.addr();
        ensure!(
            is_home_network(network)
                && port > 0
                && network.contains(remote)
                && (network.prefix_len() == 31
                    || (ip != network.network() && ip != network.broadcast())),
            "Укажите адрес и подсеть выбранной домашней сети."
        );
        let path = program
            .to_str()
            .context("Не удалось прочитать путь Host.")?;
        ensure!(
            valid_path(program, path),
            "Для доступа нужен обычный локальный путь к screen-bridge-host.exe."
        );
        let remote = remote.trunc();
        let fingerprint = Sha256::digest(format!("{}|{ip}|{port}|{remote}", path.to_lowercase()));
        let label = format!(
            "ScreenBridge Host TCP {port} - {:.16}",
            format!("{fingerprint:x}")
        );
        Ok(Self {
            path: path.to_owned(),
            ip,
            port,
            remote,
            label,
        })
    }

    fn summary(&self, access: &HomeAccess, settings: Option<&str>) -> String {
        let operation = match access.permission {
            Permission::Missing => "Разрешить входящие подключения к Host в частной сети? Windows запросит подтверждение для системной утилиты netsh.exe. Правило сохранится после завершения показа.",
            Permission::Allowed => "Разрешение Windows уже есть. Сохранить настройки Host?",
            Permission::Broad => "Действующее разрешение Windows шире выбранных параметров. ScreenBridge оставит его без изменений. Проверьте правила брандмауэра. Продолжить?",
        };
        let settings = settings
            .map(|s| format!("\n\n{s}\nБудет сохранена резервная копия host.toml."))
            .unwrap_or_default();
        format!("{operation}\n\nСеть {} (Private)\nHost {}  /  TCP {}\nАдреса Viewer {}\nПрограмма {}{settings}\n\nПродолжайте только в своей доверенной сети.",
            access.network.alias, self.ip, self.port, self.remote, self.path)
    }

    fn arguments(&self) -> String {
        // Один набор аргументов для netsh.exe без cmd.exe и интерполяции в код.
        format!("advfirewall firewall add rule name=\"{}\" dir=in action=allow enable=yes profile=private protocol=TCP localip={} localport={} remoteip={} program=\"{}\" edge=no",
            self.label, self.ip, self.port, self.remote, self.path)
    }
}

fn valid_path(program: &Path, text: &str) -> bool {
    program.is_absolute()
        && matches!(program.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)))
        && program.ends_with(r"bin\screen-bridge-host.exe")
        && !program
            .components()
            .any(|c| matches!(c, Component::ParentDir))
        && text.len() < 1024
        && text[2..]
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '\\' | ' ' | '.' | '_' | '-' | '(' | ')'))
}

fn verify_path(program: &Path) -> Result<()> {
    for entry in program.ancestors() {
        let meta = fs::symlink_metadata(entry).context("Не удалось подтвердить путь Host.")?;
        ensure!(
            meta.file_attributes() & 0x400 == 0
                && if entry == program {
                    meta.is_file()
                } else {
                    meta.is_dir()
                },
            "Путь Host содержит перенаправление. Настройка отменена."
        );
    }
    let canonical = fs::canonicalize(program)?;
    let real = canonical.to_str().and_then(|p| p.strip_prefix(r"\\?\"));
    ensure!(
        real.zip(program.to_str())
            .is_some_and(|(resolved, requested)| resolved.eq_ignore_ascii_case(requested)),
        "Нужен прямой путь к программе Host."
    );
    Ok(())
}

fn lock_setup(program: &Path, dir: &Path) -> Result<(File, File)> {
    // Утилитам Windows может потребоваться прочитать Host во время запроса.
    // Удерживаем сам EXE от замены, блокировку берем на служебном файле.
    verify_path(program)?;
    let exe = File::options().read(true).share_mode(1).open(program)?;
    let lock = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(3)
        .custom_flags(0x0020_0000)
        .open(dir.join(".host-setup.lock"))?;
    let meta = lock.metadata()?;
    ensure!(
        meta.is_file() && meta.file_attributes() & 0x400 == 0 && meta.len() == 0,
        "Не удалось получить блокировку настройки Host."
    );
    lock.try_lock()
        .context("Другое окно настраивает этот Host. Повторите проверку после завершения.")?;
    Ok((lock, exe))
}

fn add_rule(scope: &Scope, cancelled: &impl Fn() -> bool) -> Result<()> {
    let windows = PathBuf::from(std::env::var_os("SystemRoot").context("Не найден Windows.")?);
    ensure!(windows.is_absolute(), "Не найден каталог Windows.");
    let system = windows.join("System32");
    let mut child = Command::new(system.join(r"WindowsPowerShell\v1.0\powershell.exe"))
        .current_dir(&system)
        .env(
            "PSModulePath",
            system.join(r"WindowsPowerShell\v1.0\Modules"),
        )
        .env("SCREENBRIDGE_RULE", scope.arguments())
        .env("SCREENBRIDGE_HOST_PATH", &scope.path)
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            include_str!("access/confirm.ps1"),
        ])
        .creation_flags(0x0800_0000)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("Windows не удалось открыть запрос разрешения.")?;
    let deadline = Instant::now() + Duration::from_secs(120);
    while Instant::now() < deadline {
        if let Some(status) = child.try_wait()? {
            return outcome(status.code());
        }
        if cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            bail!("Запуск отменен. Проверьте состояние разрешения в Windows.");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let _ = child.kill();
    let _ = child.wait();
    bail!("Время запроса истекло. Проверьте результат в диагностике Host.");
}

fn outcome(code: Option<i32>) -> Result<()> {
    match code {
        Some(0) => Ok(()),
        Some(13) => bail!("Не удалось подтвердить владельца или местоположение программы Host. Проверьте установку."),
        Some(1223) => bail!("Запрос разрешения отменен в Windows. Показ не запущен."),
        Some(5) => {
            bail!("Windows отказала в доступе. Проверьте права администратора и политику сети.")
        }
        _ => bail!("Windows не подтвердила создание правила. Проверьте Host."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::collections::VecDeque;

    const HOST: &str = r"C:\Users\Тест ПК\AppData\Local\ScreenBridge\Portable\runtime\current\bin\screen-bridge-host.exe";

    fn scope() -> Scope {
        Scope::new(
            Path::new(HOST),
            "192.168.11.34/23".parse().unwrap(),
            9554,
            &Subnet::V4("192.168.10.0/25".parse().unwrap()),
        )
        .unwrap()
    }

    #[test]
    fn only_a_single_scoped_host_permission_is_requested() {
        let scope = scope();
        let label = &scope.label;
        assert_eq!(
            scope.arguments(),
            format!(
                r#"advfirewall firewall add rule name="{label}" dir=in action=allow enable=yes profile=private protocol=TCP localip=192.168.11.34 localport=9554 remoteip=192.168.10.0/25 program="{HOST}" edge=no"#
            )
        );
        let network = "192.168.11.34/23".parse().unwrap();
        let subnet = Subnet::V4(scope.remote);
        assert_ne!(
            scope.label,
            Scope::new(Path::new(HOST), network, 8554, &subnet)
                .unwrap()
                .label
        );
        assert!(Scope::new(Path::new(HOST), network, 0, &subnet).is_err());
        for invalid in [
            Subnet::Any,
            Subnet::V4("0.0.0.0/0".parse().unwrap()),
            Subnet::V4("10.0.0.0/8".parse().unwrap()),
        ] {
            assert!(Scope::new(Path::new(HOST), network, 9554, &invalid).is_err());
        }
        for path in [
            r"bin\screen-bridge-host.exe",
            r"\\server\app\bin\screen-bridge-host.exe",
            r"C:\%temp%\bin\screen-bridge-host.exe",
            r"C:\a\..\bin\screen-bridge-host.exe",
            r"C:\bin\screen-bridge-viewer.exe",
            r#"C:\a" b="x\bin\screen-bridge-host.exe"#,
        ] {
            assert!(Scope::new(Path::new(path), network, 9554, &subnet).is_err());
        }
    }

    fn snapshot(permission: Permission) -> HomeAccess {
        HomeAccess {
            permission,
            network: NetworkIdentity {
                id: "test".into(),
                alias: "Wi-Fi".into(),
                prefix: 23,
            },
        }
    }

    // Проверяем переходы без запуска UAC, даже на машине администратора.
    fn simulate(states: Vec<HomeAccess>, accept: bool, exit_code: i32) -> (bool, u32, u32) {
        let states = RefCell::new(VecDeque::from(states));
        let confirmations = Cell::new(0);
        let grants = Cell::new(0);
        let result = authorize_with(
            &scope(),
            None,
            |request| {
                confirmations.set(confirmations.get() + 1);
                assert!(request.text.contains(HOST));
                assert!(request.text.contains("192.168.10.0/25"));
                request.answer.send(accept).unwrap();
            },
            || Ok(states.borrow_mut().pop_front().unwrap()),
            || {
                grants.set(grants.get() + 1);
                outcome(Some(exit_code))
            },
            || Ok(()),
        );
        (result.is_ok(), confirmations.get(), grants.get())
    }

    #[test]
    fn cancel_denial_and_inconclusive_recheck_prevent_start() {
        let missing = snapshot(Permission::Missing);
        assert_eq!(simulate(vec![missing.clone()], false, 0), (false, 1, 0));
        for denied in [5, 1223, 1] {
            assert_eq!(
                simulate(vec![missing.clone(); 2], true, denied),
                (false, 1, 1)
            );
        }
        assert_eq!(simulate(vec![missing.clone(); 4], true, 0), (false, 1, 1));
        let mut changed = missing.clone();
        changed.network.id = "different".into();
        assert_eq!(simulate(vec![missing, changed], true, 0), (false, 1, 0));
    }

    #[test]
    fn delayed_permission_is_rechecked_without_a_second_grant() {
        let mut states = vec![snapshot(Permission::Missing); 3];
        states.push(snapshot(Permission::Allowed));
        assert_eq!(simulate(states, true, 0), (true, 1, 1));
    }

    #[test]
    fn exact_existing_permission_and_parallel_grant_are_reused() {
        let missing = snapshot(Permission::Missing);
        let allowed = snapshot(Permission::Allowed);
        assert_eq!(simulate(vec![allowed.clone()], false, 0), (true, 0, 0));
        assert_eq!(
            simulate(vec![missing.clone(), allowed.clone()], true, 0),
            (true, 1, 0)
        );
        assert_eq!(
            simulate(vec![missing.clone(), missing, allowed], true, 0),
            (true, 1, 1)
        );
        assert_eq!(
            simulate(vec![snapshot(Permission::Broad); 2], true, 0),
            (true, 1, 0)
        );
    }

    #[test]
    fn only_one_window_can_make_a_request_for_an_executable() {
        let directory = tempfile::tempdir().unwrap();
        let host = directory.path().join("screen-bridge-host.exe");
        fs::write(&host, b"test file").unwrap();
        let guard = lock_setup(&host, directory.path()).unwrap();
        assert_eq!(fs::read(&host).unwrap(), b"test file");
        assert!(lock_setup(&host, directory.path()).is_err());
        drop(guard);
        assert!(lock_setup(&host, directory.path()).is_ok());
    }
}
