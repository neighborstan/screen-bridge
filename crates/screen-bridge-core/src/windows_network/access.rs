//! Условия показа в домашней сети. Неизвестный результат не дает разрешения.

use super::{
    finding, listener, read_snapshot, rules, Finding, Ipv4Addr, Ipv4Net, Level, Network, Path,
    Snapshot, Subnet,
};

/// Признаки активной сети Windows на конкретном адаптере.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetworkIdentity {
    /// Идентификаторы адаптера и подключенной сети.
    pub id: String,
    /// Отображаемое имя адаптера.
    pub alias: String,
    /// Длина префикса выбранного IPv4.
    pub prefix: u8,
}

/// Разрешения для текущего пути Host без оценки доступности с другого ПК.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Permission {
    /// Нашлось разрешение с подходящими ограничениями.
    Allowed,
    /// Не найдено действующее разрешение.
    Missing,
    /// Действует более широкое разрешение.
    Broad,
}

/// Проверенная сеть и состояние входящих правил Windows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HomeAccess {
    /// Проверенный частный профиль и адаптер.
    pub network: NetworkIdentity,
    /// Разрешения входящего доступа для выбранного адреса.
    pub permission: Permission,
}

fn unknown() -> Finding {
    finding(
        Level::Unknown,
        "PROFILE_UNKNOWN",
        "Не удалось однозначно определить активную сеть Windows.",
        "Проверьте выбранный адрес и повторите проверку сети.",
    )
}

fn identity(network: Option<&Network>) -> Result<NetworkIdentity, Finding> {
    let network = network.ok_or_else(unknown)?;
    match network.profile.as_str() {
        "Public" => return Err(finding(
            Level::Warning,
            "PROFILE_PUBLIC",
            format!("Сеть {} отмечена как общедоступная (Public).", network.alias.replace(char::is_control, " ")),
            "Частный профиль подходит только для доверенной домашней сети. Проверьте профиль в параметрах Windows.",
        )),
        "Domain" => return Err(finding(Level::Warning, "PROFILE_DOMAIN", "Выбран доменный профиль Windows.", "Для домашнего показа выберите частную сеть.")),
        "Private" => {}
        _ => return Err(unknown()),
    }
    if network.id.is_empty()
        || network.id.contains(char::is_control)
        || network.alias.trim().is_empty()
        || network.alias.contains(char::is_control)
        || !(1..=32).contains(&network.prefix)
    {
        return Err(unknown());
    }
    Ok(NetworkIdentity {
        id: network.id.clone(),
        alias: network.alias.clone(),
        prefix: network.prefix,
    })
}

/// Возвращает текущий частный профиль для заданного IPv4 без чтения правил и портов.
pub fn private_network(ip: Ipv4Addr) -> Result<NetworkIdentity, Finding> {
    if !ip.is_private() {
        return Err(unknown());
    }
    identity(
        read_snapshot(ip, 0, "Network", "")
            .and_then(|snap| snap.network)
            .as_ref(),
    )
}

/// Проверяет готовность к запуску Host. Не меняет профиль сети или правила.
pub fn home_access(
    ip: Ipv4Addr,
    port: u16,
    program: &Path,
    subnet: &Subnet,
    rule_label: &str,
) -> Result<HomeAccess, Finding> {
    if !ip.is_private()
        || port == 0
        || !program.is_absolute()
        || !program
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("screen-bridge-host.exe"))
        || rule_label.trim().is_empty()
        || rule_label.contains(char::is_control)
    {
        return Err(finding(
            Level::Error,
            "HOST_TARGET",
            "Не удалось проверить параметры запуска Host.",
            "Проверьте адрес, порт и путь программы.",
        ));
    }
    let snapshot = read_snapshot(ip, port, "Access", rule_label).ok_or_else(unknown)?;
    assess(snapshot, ip, port, program, subnet)
}

fn assess(
    snapshot: Snapshot,
    ip: Ipv4Addr,
    port: u16,
    program: &Path,
    subnet: &Subnet,
) -> Result<HomeAccess, Finding> {
    let active = snapshot.network.as_ref().ok_or_else(unknown)?;
    let network = identity(Some(active))?;
    let lan = Ipv4Net::new(ip, network.prefix).map_err(|_| unknown())?;
    if !lan.network().is_private()
        || !lan.broadcast().is_private()
        || lan.prefix_len() == 32
        || !matches!(subnet, Subnet::V4(net) if net.prefix_len() > 0 && lan.contains(net))
    {
        return Err(finding(
            Level::Error,
            "SUBNET_MISMATCH",
            "Подсеть доступа не ограничена выбранной сетью.",
            "Проверьте маску и подсеть доступа Host.",
        ));
    }
    let permission = rules::permission(&snapshot, active, ip, port, program, subnet)?;
    let listeners = snapshot.listeners.as_deref();
    if listeners != Some(&[]) {
        let mut status = listener(listeners, program, port);
        if status.code == "PORT_HOST" {
            status.level = Level::Warning;
            status.action = "Остановите работающий Host перед новым запуском.".into();
        }
        return Err(status);
    }
    Ok(HomeAccess {
        network,
        permission,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot() -> Snapshot {
        Snapshot {
            network: Some(Network {
                id: "adapter-network".into(),
                alias: "Wi-Fi".into(),
                prefix: 23,
                profile: "Private".into(),
            }),
            listeners: Some(vec![]),
            labels: Some(0),
            restricted: Some(false),
            rules: Some(vec![]),
        }
    }

    fn check(snapshot: Snapshot) -> Result<Permission, &'static str> {
        assess(
            snapshot,
            Ipv4Addr::new(192, 168, 11, 45),
            9554,
            Path::new(r"C:\ScreenBridge\screen-bridge-host.exe"),
            &Subnet::V4("192.168.10.0/23".parse().unwrap()),
        )
        .map(|a| a.permission)
        .map_err(|e| e.code)
    }

    #[test]
    fn missing_requires_positive_profile_and_complete_policy() {
        assert_eq!(check(snapshot()), Ok(Permission::Missing));
        assert_eq!(
            check(Snapshot {
                network: None,
                ..snapshot()
            }),
            Err("PROFILE_UNKNOWN")
        );
        assert_eq!(
            check(Snapshot {
                rules: None,
                ..snapshot()
            }),
            Err("FIREWALL_UNKNOWN")
        );
        assert_eq!(
            check(Snapshot {
                restricted: Some(true),
                ..snapshot()
            }),
            Err("FIREWALL_POLICY")
        );
        assert_eq!(
            check(Snapshot {
                labels: Some(1),
                ..snapshot()
            }),
            Err("FIREWALL_CONFLICT")
        );
        assert_eq!(
            check(Snapshot {
                listeners: None,
                ..snapshot()
            }),
            Err("PORT_UNKNOWN")
        );
        assert_eq!(
            check(Snapshot {
                listeners: Some(vec![r"C:\ScreenBridge\screen-bridge-host.exe".into()]),
                ..snapshot()
            }),
            Err("PORT_HOST")
        );
    }

    #[test]
    fn no_implicit_trust_for_public_or_changed_network() {
        for (profile, code) in [
            ("Public", "PROFILE_PUBLIC"),
            ("Domain", "PROFILE_DOMAIN"),
            ("", "PROFILE_UNKNOWN"),
        ] {
            let mut s = snapshot();
            s.network.as_mut().unwrap().profile = profile.into();
            assert_eq!(check(s), Err(code));
        }
        let mut changed = snapshot();
        changed.network.as_mut().unwrap().prefix = 24;
        assert_eq!(check(changed), Err("SUBNET_MISMATCH"));
        let mut no_id = snapshot();
        no_id.network.as_mut().unwrap().id.clear();
        assert_eq!(check(no_id), Err("PROFILE_UNKNOWN"));
    }
}
