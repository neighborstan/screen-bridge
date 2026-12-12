//! Настройка установленного Host. План не меняет файлы до явного согласия.

use std::fs;
use std::io::Write;
use std::os::windows::{fs::MetadataExt, process::CommandExt};
use std::path::{Component, Path, PathBuf, Prefix};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{bail, ensure, Context, Result};
use ipnet::Ipv4Net;
use screen_bridge_core::config::{parse_host_toml, validate_host, HostConfig};
use screen_bridge_core::net::{parse_subnet, Subnet};
use screen_bridge_portable::{interfaces, is_home_network};
use serde::Deserialize;
use toml::Spanned;

// В исходном и новом тексте есть секрет. Не выводим их даже через Debug.
pub(crate) struct Change {
    path: PathBuf,
    network: Ipv4Net,
    original: String,
    updated: String,
    summary: String,
    port: u16,
    subnet: Subnet,
}

pub(crate) fn plan(path: &Path, network: Ipv4Net) -> Result<Change> {
    check_adapter(network)?;
    let change = prepare(path, read(path)?, network)?;
    if change.changed() {
        check_access(path, None)?;
    }
    Ok(change)
}

impl Change {
    pub(crate) fn summary(&self) -> String {
        self.summary.clone()
    }

    pub(crate) fn changed(&self) -> bool {
        self.original != self.updated
    }

    pub(crate) fn port(&self) -> u16 {
        self.port
    }

    pub(crate) fn subnet(&self) -> &Subnet {
        &self.subnet
    }

    pub(crate) fn apply(self) -> Result<PathBuf> {
        ensure!(self.changed(), "Настройки Host уже подходят.");
        let path = &self.path;
        let parent = path.parent().context("Не найден каталог Host.")?;
        let verify = || -> Result<()> {
            ensure!(
                read(path)? == self.original,
                "host.toml изменился. Повторите проверку и подтвердите новые настройки."
            );
            Ok(())
        };
        verify()?;
        let mut backup = tempfile::Builder::new()
            .prefix("host-")
            .suffix(".toml.bak")
            .tempfile_in(parent)?;
        let mut candidate = tempfile::NamedTempFile::new_in(parent)?;
        // Проверяем фактические права обоих новых файлов до записи ключа.
        check_access(path, Some((backup.path(), candidate.path())))?;
        backup.write_all(self.original.as_bytes())?;
        backup.as_file().sync_all()?;
        candidate.write_all(self.updated.as_bytes())?;
        candidate.as_file().sync_all()?;
        check_adapter(self.network)?;
        verify()?;
        let (_, saved) = backup
            .keep()
            .context("Не удалось сохранить копию host.toml.")?;
        candidate.persist(path).context(
            "Не удалось заменить host.toml. Закройте редактор настроек и повторите проверку.",
        )?;
        Ok(saved)
    }
}

fn check_adapter(network: Ipv4Net) -> Result<()> {
    ensure!(
        interfaces()?.iter().any(|(_, current)| *current == network),
        "Выбранный адрес или маска сети изменились. Повторите выбор сети."
    );
    Ok(())
}

fn read(path: &Path) -> Result<String> {
    ensure!(
        path.is_absolute()
            && matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)))
            && !path.components().any(|p| p == Component::ParentDir)
            && path.file_name().is_some_and(|s| s == "host.toml"),
        "Для изменения настроек нужен локальный файл host.toml."
    );
    for part in path.ancestors() {
        let metadata =
            fs::symlink_metadata(part).context("Не удалось проверить путь к host.toml.")?;
        // FILE_ATTRIBUTE_REPARSE_POINT включает junction и символьные ссылки.
        ensure!(
            metadata.file_attributes() & 0x400 == 0,
            "Путь к host.toml содержит ссылку. Изменение отменено."
        );
        if part == path {
            ensure!(
                metadata.is_file() && metadata.len() <= 65536,
                "Нужен обычный файл host.toml до 64 КиБ."
            );
        }
    }
    fs::read_to_string(path).context("Не удалось прочитать host.toml в UTF-8.")
}

fn check_access(path: &Path, staged: Option<(&Path, &Path)>) -> Result<()> {
    // Старый установщик мог выдать группе Users права изменения. Не создаем
    // в такой папке копий с ключом и не меняем ACL автоматически.
    const SCRIPT: &str = r#"
$ErrorActionPreference = "Stop"
$file = Get-Item -LiteralPath $env:SCREENBRIDGE_SETTINGS -Force
$me = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
$sid = [Security.Principal.SecurityIdentifier]
$trusted = @($me, "S-1-5-18", "S-1-5-32-544")
if ([IO.DriveInfo]::new($file.Directory.Root.FullName).DriveType -ne "Fixed" -or $file.LinkType) { exit 1 }
$items = @($file, $file.Directory)
if ($env:SCREENBRIDGE_BACKUP) {
    $items += Get-Item -LiteralPath $env:SCREENBRIDGE_BACKUP, $env:SCREENBRIDGE_CANDIDATE -Force
}
foreach ($item in $items) {
    if ($item.LinkType) { exit 1 }
    $acl = $item.GetAccessControl()
    if ($acl.GetOwner($sid).Value -ne $me) { exit 1 }
    $rules = $acl.GetAccessRules($true, $true, $sid)
    if (!$rules.Count) { exit 1 }
    foreach ($rule in $rules) {
        if ($rule.AccessControlType -eq "Allow" -and $rule.IdentityReference.Value -notin $trusted) { exit 1 }
    }
}
exit 0
"#;
    let system = PathBuf::from(std::env::var_os("SystemRoot").context("Не найден Windows.")?)
        .join(r"System32\WindowsPowerShell\v1.0");
    ensure!(system.is_absolute(), "Не найден каталог Windows.");
    let (backup, candidate) = staged.unwrap_or((Path::new(""), Path::new("")));
    let mut child = Command::new(system.join("powershell.exe"))
        .current_dir(&system)
        .env("PSModulePath", system.join("Modules"))
        .env("SCREENBRIDGE_SETTINGS", path)
        .env("SCREENBRIDGE_BACKUP", backup)
        .env("SCREENBRIDGE_CANDIDATE", candidate)
        .args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT])
        .creation_flags(0x0800_0000)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("Не удалось проверить права на host.toml.")?;
    let deadline = Instant::now() + Duration::from_secs(6);
    while Instant::now() < deadline {
        if let Some(status) = child.try_wait()? {
            ensure!(status.success(), "Не удалось подтвердить, что host.toml и его папка защищены от других пользователей. Проверьте права или используйте portable.");
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    let _ = child.kill();
    let _ = child.wait();
    bail!("Windows не ответила при проверке прав на host.toml.");
}

#[derive(Deserialize)]
struct Positions {
    server: Option<Spanned<Fields>>,
    security: Spanned<Fields>,
}

#[derive(Deserialize)]
struct Fields {
    bind_ip: Option<Spanned<String>>,
    allow_subnet: Option<Spanned<String>>,
}

fn validated(text: &str) -> Result<HostConfig> {
    Ok(validate_host(parse_host_toml(text)?)?)
}

fn prepare(path: &Path, original: String, network: Ipv4Net) -> Result<Change> {
    let ip = network.addr();
    let lan = network.trunc();
    ensure!(
        is_home_network(network)
            && (lan.prefix_len() == 31 || (ip != lan.network() && ip != lan.broadcast())),
        "Выберите IPv4 домашней сети."
    );
    let mut config = validated(&original)?;
    let positions: Positions = toml::from_str(&original)
        .map_err(|_| anyhow::anyhow!("Проверьте разделы server и security в host.toml."))?;
    let old_ip = config
        .server
        .bind_ip
        .map_or_else(|| "автоматически".into(), |v| v.to_string());
    let old = &config.security.allow_subnet;
    let access = &positions.security.get_ref().allow_subnet;
    let previous = parse_subnet(old)?;
    let subnet = match previous {
        Subnet::V4(net)
            if access.is_some() && !(net.addr().is_loopback() && net.prefix_len() == 32) =>
        {
            if lan.contains(&net) {
                net.trunc()
            } else if net.contains(&lan) {
                lan
            } else {
                bail!("Разрешенная подсеть Viewer не пересекается с выбранной сетью. Сверьте security.allow_subnet в host.toml.");
            }
        }
        _ => lan,
    };
    let port = config.server.port;
    let summary =
        format!("Адрес Host   {old_ip} → {ip}\nПодсеть Viewer   {old} → {subnet}\nПорт TCP {port}");
    let mut updated = original.clone();
    if access.is_none() || previous != Subnet::V4(subnet) {
        config.security.allow_subnet = subnet.to_string();
        edit(
            &mut updated,
            Some(&positions.security),
            access.as_ref(),
            "allow_subnet",
            &subnet.to_string(),
        )?;
    }
    if config.server.bind_ip != Some(ip) {
        config.server.bind_ip = Some(ip);
        // Позиции относятся к исходному тексту. После первой замены смещения могли измениться.
        let edited: Positions = toml::from_str(&updated)
            .map_err(|_| anyhow::anyhow!("Проверьте формат настроек Host."))?;
        let server = edited.server.as_ref();
        edit(
            &mut updated,
            server,
            server.and_then(|s| s.get_ref().bind_ip.as_ref()),
            "bind_ip",
            &ip.to_string(),
        )?;
    }
    ensure!(
        validated(&updated)? == validate_host(config)?,
        "Не удалось сохранить остальные настройки Host без изменений."
    );
    Ok(Change {
        path: path.into(),
        network,
        original,
        updated,
        summary,
        port,
        subnet: Subnet::V4(subnet),
    })
}

fn edit(
    text: &mut String,
    section: Option<&Spanned<Fields>>,
    field: Option<&Spanned<String>>,
    key: &str,
    value: &str,
) -> Result<()> {
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    if let Some(field) = field {
        text.replace_range(field.span(), &format!("\"{value}\""));
    } else if let Some(section) = section {
        let span = section.span();
        ensure!(
            text[span.clone()].starts_with('['),
            "Для изменения настроек нужны отдельные разделы [server] и [security]."
        );
        let end = text[span.end..]
            .find('\n')
            .map_or(text.len(), |i| span.end + i);
        let end = if text[..end].ends_with('\r') {
            end - 1
        } else {
            end
        };
        text.insert_str(end, &format!("{newline}{key} = \"{value}\""));
    } else {
        text.push_str(&format!(
            "{newline}[server]{newline}{key} = \"{value}\"{newline}"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "test-key-not-for-production";
    const LAN: &str = "192.168.10.17/23";

    fn source(subnet: &str) -> String {
        format!("[security]\r\naccess_token = \"{KEY}\"\r\n  allow_subnet  =  \"{subnet}\" # сеть\r\n[server] # экран\r\nbind_ip=\"127.0.0.1\"\r\nport=9554")
    }

    fn preview(input: String) -> Result<Change> {
        prepare(Path::new("host.toml"), input, LAN.parse().unwrap())
    }

    #[test]
    fn only_selected_values_change_with_nonstandard_port_and_crlf() {
        for subnet in ["any", "0.0.0.0/0", "127.0.0.1/32", "192.168.0.0/16"] {
            let change = preview(source(subnet)).unwrap();
            assert!(change.changed());
            assert_eq!(change.port(), 9554);
            assert_eq!(*change.subnet(), parse_subnet("192.168.10.0/23").unwrap());
            assert_eq!(
                change.updated,
                source("192.168.10.0/23").replace("127.0.0.1", "192.168.10.17")
            );
            assert!(!change.summary().contains(KEY));
            assert!(!preview(change.updated).unwrap().changed());
        }
    }

    #[test]
    fn preserve_a_narrower_allowlist_and_leave_commented_examples_intact() {
        let input = source("192.168.11.32/28").replace("bind_ip=", "# bind_ip=");
        let change = preview(input.clone()).unwrap();
        assert_eq!(
            change.updated,
            input.replace("# экран", "# экран\r\nbind_ip = \"192.168.10.17\"")
        );
        let change = preview(format!("[security]\naccess_token = \"{KEY}\"\n")).unwrap();
        assert!(change
            .updated
            .contains("allow_subnet = \"192.168.10.0/23\""));
        assert!(change
            .updated
            .contains("[server]\nbind_ip = \"192.168.10.17\""));
    }

    #[test]
    fn invalid_config_or_unrelated_subnet_must_not_generate_an_edit() {
        for input in [
            source("10.0.0.0/8"),
            source("any") + "\nunknown = 3",
            source("any").replace("port=9554", "port=0"),
            source("any").replace(KEY, "change-me-please-16"),
            source("any").replace(KEY, "invalid\"secret"),
        ] {
            let error = preview(input).err().unwrap();
            assert!(!format!("{error:#}").contains(KEY));
        }
        for network in [
            "10.1.1.2/0",
            "8.8.8.8/24",
            "192.168.1.1/32",
            "127.0.0.1/8",
            "192.168.10.255/24",
        ] {
            assert!(prepare(
                Path::new("host.toml"),
                source("any"),
                network.parse().unwrap()
            )
            .is_err());
        }
    }

    #[test]
    fn concurrent_edit_must_abort_before_creating_any_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("host.toml");
        let change = prepare(&path, source("any"), LAN.parse().unwrap()).unwrap();
        fs::write(&path, source("127.0.0.1/32")).unwrap();
        assert!(change
            .apply()
            .unwrap_err()
            .to_string()
            .contains("изменился"));
        assert_eq!(fs::read_to_string(path).unwrap(), source("127.0.0.1/32"));
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    #[ignore = "requires a private Windows temp directory and an active LAN adapter"]
    fn private_directory_and_active_interface_allow_a_backed_up_change() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("host.toml");
        fs::write(&path, source("any")).unwrap();
        let network = interfaces()
            .unwrap()
            .into_iter()
            .map(|(_, network)| network)
            .find(|network| is_home_network(*network))
            .unwrap();
        let change = plan(&path, network).unwrap();
        let backup = change.apply().unwrap();
        assert_eq!(fs::read_to_string(&backup).unwrap(), source("any"));
        check_access(&backup, None).unwrap();
        assert!(!plan(&path, network).unwrap().changed());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
        fs::hard_link(&path, dir.path().join("another.toml")).unwrap();
        assert!(check_access(&path, None).is_err());
    }
}
