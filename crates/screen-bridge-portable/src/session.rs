//! Разовый доступ к экрану в пределах выбранной сети. Ничего не сохраняется.

use std::net::Ipv4Addr;

use anyhow::{bail, ensure, Context, Result};
use if_addrs::{IfAddr, IfOperStatus};
use ipnet::Ipv4Net;

// 32 символа без похожих 0/O и 1/I. Каждому символу соответствуют ровно 5 бит.
const ALPHABET: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
const KEY_LEN: usize = 16;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Role {
    Host,
    Viewer,
}

impl Role {
    pub(crate) fn file_name(self) -> &'static str {
        match self {
            Self::Host => "screen-bridge-host.exe",
            Self::Viewer => "screen-bridge-viewer.exe",
        }
    }
}

pub(crate) struct Session {
    pub role: Role,
    pub address: Ipv4Addr,
    key: String,
    network: Ipv4Net,
}

/// Пары из названия интерфейса и IPv4 с фактической длиной префикса.
pub(crate) fn interfaces() -> Result<Vec<(String, Ipv4Net)>> {
    let mut choices = Vec::new();
    for adapter in if_addrs::get_if_addrs()? {
        let IfAddr::V4(v4) = adapter.addr else {
            continue;
        };
        if adapter.oper_status != IfOperStatus::Up || adapter.is_p2p {
            continue;
        }
        let network = Ipv4Net::new(v4.ip, v4.prefixlen)?;
        if is_home_network(network) {
            choices.push((format!("{}  /  {}", v4.ip, adapter.name), network));
        }
    }
    choices.sort_by_key(|(_, net)| net.addr());
    choices.dedup_by_key(|(_, net)| net.addr());
    choices.push((
        "127.0.0.1  /  Только этот ПК".into(),
        Ipv4Net::new(Ipv4Addr::LOCALHOST, 32)?,
    ));
    Ok(choices)
}

fn is_home_network(net: Ipv4Net) -> bool {
    net.network().is_private() && net.broadcast().is_private() && net.prefix_len() < 32
}

impl Session {
    pub(crate) fn host(network: Ipv4Net) -> Result<Self> {
        ensure!(
            is_home_network(network) || network == Ipv4Net::new(Ipv4Addr::LOCALHOST, 32)?,
            "Выберите домашнюю сеть или локальную проверку"
        );
        let mut bytes = [0; KEY_LEN];
        getrandom::fill(&mut bytes)
            .map_err(|_| anyhow::anyhow!("Не удалось создать ключ сеанса"))?;
        let key = bytes
            .iter()
            .map(|b| char::from(ALPHABET[usize::from(b & 31)]))
            .collect();
        Ok(Self {
            role: Role::Host,
            address: network.addr(),
            key,
            network,
        })
    }

    fn viewer_address(host: &str, networks: &[(String, Ipv4Net)]) -> Result<(Ipv4Addr, Ipv4Net)> {
        let address: Ipv4Addr = host
            .trim()
            .parse()
            .context("Введите IPv4 из окна Host, без порта")?;
        let network = networks
            .iter()
            .map(|(_, net)| *net)
            .find(|net| net.contains(&address))
            .context("Адрес Host вне локальной сети. Проверьте адрес и подключение обоих ПК")?;
        if network.prefix_len() < 31
            && (address == network.broadcast() || address == network.network())
        {
            bail!("Укажите адрес компьютера, а не адрес сети или рассылки");
        }
        Ok((address, network))
    }

    // Проверке нужен только адрес. Не читаем ключ Viewer и не передаем его
    // диагностике. Создаем отдельные валидные настройки без доступа к сеансу.
    pub(crate) fn viewer_check(host: &str, networks: &[(String, Ipv4Net)]) -> Result<Self> {
        let (address, network) = Self::viewer_address(host, networks)?;
        Ok(Self {
            role: Role::Viewer,
            address,
            ..Self::host(network)?
        })
    }

    pub(crate) fn viewer(host: &str, key: &str, networks: &[(String, Ipv4Net)]) -> Result<Self> {
        let (address, network) = Self::viewer_address(host, networks)?;
        let key = key.trim().replace([' ', '-'], "").to_ascii_uppercase();
        ensure!(
            key.len() == KEY_LEN && key.bytes().all(|b| ALPHABET.contains(&b)),
            "Введите 16 символов ключа из окна Host"
        );
        Ok(Self {
            role: Role::Viewer,
            address,
            key,
            network,
        })
    }

    pub(crate) fn display_key(&self) -> String {
        self.key
            .as_bytes()
            .chunks(4)
            .map(String::from_utf8_lossy)
            .collect::<Vec<_>>()
            .join("-")
    }

    pub(crate) fn config(&self) -> String {
        // В шаблон попадают только типизированные IPv4, CIDR и символы ALPHABET.
        match self.role {
            Role::Host => format!(
                "[server]\nbind_ip = \"{}\"\n[security]\nallow_subnet = \"{}\"\naccess_token = \"{}\"\n",
                self.address, self.network.trunc(), self.key
            ),
            Role::Viewer => format!(
                "[connection]\nhost = \"{}\"\naccess_token = \"{}\"\n", self.address, self.key
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use screen_bridge_core::config::{
        parse_host_toml, parse_viewer_toml, validate_host, validate_viewer,
    };

    #[test]
    fn both_roles_accept_the_same_session_without_files() {
        let net = "192.168.10.43/23".parse().unwrap();
        let host = Session::host(net).unwrap();
        let viewer = Session::viewer(
            "192.168.10.43",
            &host.display_key().to_lowercase(),
            &[("LAN".into(), net)],
        )
        .unwrap();
        let host = validate_host(parse_host_toml(&host.config()).unwrap()).unwrap();
        let viewer = validate_viewer(parse_viewer_toml(&viewer.config()).unwrap()).unwrap();
        assert_eq!(host.security.allow_subnet, "192.168.10.0/23");
        assert_eq!(host.security.access_token, viewer.connection.access_token);
        assert_eq!(host.server.port, viewer.connection.port);
        assert_eq!(host.server.max_clients, 1);
    }

    #[test]
    fn loopback_is_local_and_keys_rotate() {
        let net = "127.0.0.1/32".parse().unwrap();
        let a = Session::host(net).unwrap();
        assert!(a.config().contains("127.0.0.1/32"));
        assert!(a.key != Session::host(net).unwrap().key);
        assert!(Session::viewer("127.0.0.1", &a.display_key(), &[("Local".into(), net)]).is_ok());
    }

    #[test]
    fn reject_other_networks_and_invalid_keys() {
        for net in ["0.0.0.0/0", "127.0.0.1/8", "192.168.1.1/8", "8.8.8.8/24"] {
            assert!(Session::host(net.parse().unwrap()).is_err());
        }
        let networks = [("LAN".into(), "10.0.0.42/24".parse().unwrap())];
        let check = Session::viewer_check("10.0.0.10", &networks).unwrap();
        assert!(check.role == Role::Viewer);
        assert_eq!(check.address, Ipv4Addr::new(10, 0, 0, 10));
        for bad in [
            "10.0.1.1",
            "10.0.0.255",
            "10.0.0.0",
            "rtsp://user:pass@10.0.0.1",
        ] {
            assert!(Session::viewer_check(bad, &networks).is_err());
            assert!(Session::viewer(bad, "ABCDEFGHJKLMNPQR", &networks).is_err());
        }
        assert!(Session::viewer("10.0.0.1", "A\"AAAAAAAABBBBBB", &networks).is_err());
    }
}
