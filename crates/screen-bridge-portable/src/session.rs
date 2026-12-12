//! Разовый доступ к экрану в пределах выбранной сети. Ничего не сохраняется.

use std::net::Ipv4Addr;

use anyhow::{bail, ensure, Context, Result};
use ipnet::Ipv4Net;
use screen_bridge_portable::is_home_network;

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
    pub(crate) network: Ipv4Net,
}

// Не выводить через Debug. Ключ действует до остановки Host.
pub(crate) struct Invitation {
    pub(crate) address: Ipv4Addr,
    pub(crate) key: String,
}

impl Invitation {
    pub(crate) fn text(&self) -> String {
        format!("ScreenBridge {} {}", self.address, self.key)
    }

    pub(crate) fn parse(text: &str, networks: &[(String, Ipv4Net)]) -> Result<Self> {
        const INVALID: &str = "Скопируйте сообщение с IP и ключом целиком и повторите вставку.";
        let mut parts = text.split_whitespace();
        let first = parts.next().context(INVALID)?;
        let ip = if first.eq_ignore_ascii_case("ScreenBridge") {
            parts.next().context(INVALID)?
        } else {
            first
        };
        let key = parts.next().context(INVALID)?;
        ensure!(parts.next().is_none(), INVALID);
        // Те же ограничения на сеть и ключ, что при ручном вводе.
        let session = Session::viewer(ip, key, networks)?;
        Ok(session.invitation())
    }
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

    pub(crate) fn invitation(&self) -> Invitation {
        Invitation {
            address: self.address,
            key: self.display_key(),
        }
    }

    fn display_key(&self) -> String {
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
    fn invitation_carries_only_the_active_ip_and_grouped_key() {
        let net = "192.168.10.43/23".parse().unwrap();
        let networks = [("Wi-Fi".into(), net)];
        let host = Session::host(net).unwrap();
        let text = host.invitation().text();
        assert!(text == format!("ScreenBridge 192.168.10.43 {}", host.display_key()));
        let pasted = Invitation::parse(&text, &networks).unwrap();
        let viewer = Session::viewer(&pasted.address.to_string(), &pasted.key, &networks).unwrap();
        assert!(viewer.address == host.address && viewer.key == host.key);
    }

    #[test]
    fn messenger_whitespace_case_and_unlabelled_text_are_accepted() {
        let networks = [("Local".into(), "127.0.0.1/32".parse().unwrap())];
        for text in [
            "  ScreenBridge\u{a0}127.0.0.1\r\nABCD-EFGH-JKLM-NPQR\n",
            "127.0.0.1 abcdefghjklmnpqr",
        ] {
            let pasted = Invitation::parse(text, &networks).unwrap();
            assert_eq!(pasted.address, Ipv4Addr::LOCALHOST);
            assert!(pasted.key == "ABCD-EFGH-JKLM-NPQR");
        }
    }

    #[test]
    fn invalid_or_ambiguous_invitation_never_echoes_the_message() {
        let networks = [("LAN".into(), "10.0.0.42/24".parse().unwrap())];
        for text in [
            "",
            "ScreenBridge 10.0.0.5",
            "ScreenBridge 10.0.0.5 ABCDE",
            "ScreenBridge 10.0.0.5 ABCD-EFGH-JKLM-NPQ0",
            "ScreenBridge 10.0.1.5 ABCD-EFGH-JKLM-NPQR",
            "ScreenBridge 10.0.0.5:8554 ABCD-EFGH-JKLM-NPQR",
            "ScreenBridge rtsp://10.0.0.5 ABCD-EFGH-JKLM-NPQR",
            "ScreenBridge 10.0.0.5 ABCD-EFGH-JKLM-NPQR\n10.0.0.4 ABCD-EFGH-JKLM-NPQR",
        ] {
            let error = Invitation::parse(text, &networks).err().unwrap();
            assert!(!format!("{error:#}").contains("ABCD"));
        }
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
