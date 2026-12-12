use super::{finding, same_program, Finding, Ipv4Addr, Ipv4Net, Level, Network, Path, Subnet};
use serde::Deserialize;

#[derive(Deserialize)]
pub(super) struct Rule {
    program: String,
    profile: String,
    action: String,
    protocol: String,
    ports: Vec<String>,
    interfaces: Vec<String>,
    local: Vec<String>,
    remote: Vec<String>,
    limited: bool,
}

fn contains_port(value: &str, port: u16) -> bool {
    if let Some((start, end)) = value.split_once('-') {
        return matches!((start.parse::<u16>(), end.parse::<u16>()), (Ok(a), Ok(b)) if (a..=b).contains(&port));
    }
    value == "Any" || value.parse() == Ok(port)
}

fn addresses(value: &str, lan: Ipv4Net) -> Option<(Ipv4Addr, Ipv4Addr)> {
    if let Some((start, end)) = value.split_once('-') {
        return Some((start.parse().ok()?, end.parse().ok()?));
    }
    if let Ok(ip) = value.parse::<Ipv4Addr>() {
        return Some((ip, ip));
    }
    let net = match value {
        "Any" => Ipv4Net::default(),
        "LocalSubnet" | "LocalSubnet4" => lan,
        _ => value.parse().ok()?,
    };
    Some((net.network(), net.broadcast()))
}

#[derive(Debug, PartialEq)]
enum Match {
    Unrelated,
    OtherPath,
    Limited,
    Block,
    Broad,
    Allow,
}

impl Rule {
    fn classify(
        &self,
        network: &Network,
        ip: Ipv4Addr,
        port: u16,
        program: &Path,
        subnet: &Subnet,
    ) -> Match {
        if !self.ports.iter().any(|value| contains_port(value, port)) {
            return Match::Unrelated;
        }
        // В снимке остаются только пути к Host и правила для всех программ.
        if self.program != "Any" && !same_program(&self.program, program) {
            return Match::OtherPath;
        }
        if !self
            .profile
            .split(',')
            .any(|p| p.trim() == "Any" || p.trim() == network.profile)
            || !self
                .interfaces
                .iter()
                .any(|s| s == "Any" || s.to_lowercase() == network.alias.to_lowercase())
        {
            return Match::Unrelated;
        }
        let Ok(lan) = Ipv4Net::new(ip, network.prefix) else {
            return Match::Limited;
        };
        let mut local = false;
        for value in &self.local {
            let Some((a, b)) = addresses(value, lan) else {
                return Match::Limited;
            };
            local |= (a..=b).contains(&ip);
        }
        if !local {
            return Match::Unrelated;
        }
        let scope = match subnet {
            Subnet::V4(net) if net.prefix_len() != 0 => *net,
            _ => lan,
        };
        let mut some = false;
        let mut full = false;
        let mut wider = false;
        for value in &self.remote {
            let Some((a, b)) = addresses(value, lan) else {
                return Match::Limited;
            };
            some |= b >= scope.network() && a <= scope.broadcast();
            full |= a <= scope.network() && b >= scope.broadcast();
            wider |= a < scope.network() || b > scope.broadcast();
        }
        if !some {
            return Match::Unrelated;
        }
        if self.limited {
            return Match::Limited;
        }
        if self.action == "Block" {
            return Match::Block;
        }
        if !full || self.action != "Allow" {
            return Match::Limited;
        }
        if wider
            || self.program == "Any"
            || self.protocol == "Any"
            || self.profile != "Private"
            || self.ports.len() != 1
            || self.ports[0].parse() != Ok(port)
            || self
                .remote
                .iter()
                .any(|s| s == "LocalSubnet" || s == "LocalSubnet4")
        {
            return Match::Broad;
        }
        Match::Allow
    }
}

pub(super) fn inspect(
    rules: Option<Vec<Rule>>,
    network: &Network,
    ip: Ipv4Addr,
    port: u16,
    program: &Path,
    subnet: &Subnet,
) -> Vec<Finding> {
    let matches: Vec<_> = rules
        .iter()
        .flatten()
        .map(|rule| rule.classify(network, ip, port, program, subnet))
        .collect();
    let mut results = Vec::new();
    if matches.contains(&Match::OtherPath) {
        results.push(finding(
            Level::Warning,
            "FIREWALL_OTHER_PATH",
            "Есть правила для другой копии Host.",
            "Сверьте путь программы в брандмауэре Windows с текущим Host.",
        ));
    }
    let review = "Сверьте путь Host, профиль, порт TCP и удаленную подсеть в брандмауэре Windows.";
    if matches.contains(&Match::Broad) {
        results.push(finding(
            Level::Warning,
            "FIREWALL_BROAD",
            format!("Правило для TCP {port} выходит за рамки одного Host, порта, частного профиля или выбранной подсети."),
            review,
        ));
    }
    if matches.contains(&Match::Block) {
        results.push(finding(
            Level::Warning,
            "FIREWALL_BLOCK",
            format!("Есть правило блокировки TCP {port} для всей подсети или части адресов."),
            review,
        ));
    } else if rules.is_none() || matches.contains(&Match::Limited) {
        results.push(finding(
            Level::Unknown,
            "FIREWALL_UNKNOWN",
            "Нет полных данных о правилах брандмауэра Windows.",
            review,
        ));
    } else if matches.contains(&Match::Allow) {
        results.push(finding(
            Level::Info,
            "FIREWALL_MATCH",
            format!("Найдено правило для этого Host и TCP {port}."),
            "Проверьте соединение с Viewer на другом ПК.",
        ));
    } else if !matches.contains(&Match::Broad) {
        results.push(finding(
            Level::Warning,
            "FIREWALL_MISSING",
            format!("Не найдено подходящего входящего разрешения для Host и TCP {port}."),
            review,
        ));
    }
    results
}

#[cfg(test)]
mod tests {
    use super::*;
    const HOST: &str = r"C:\ScreenBridge\screen-bridge-host.exe";

    fn rule() -> Rule {
        Rule {
            program: HOST.into(),
            profile: "Private".into(),
            action: "Allow".into(),
            protocol: "TCP".into(),
            ports: vec!["9554".into()],
            interfaces: vec!["Any".into()],
            local: vec!["Any".into()],
            remote: vec!["192.168.10.0/23".into()],
            limited: false,
        }
    }

    fn check(rules: Vec<Rule>) -> Vec<&'static str> {
        let adapter = Network {
            alias: "Ethernet".into(),
            prefix: 23,
            profile: "Private".into(),
        };
        inspect(
            Some(rules),
            &adapter,
            Ipv4Addr::new(192, 168, 11, 45),
            9554,
            Path::new(HOST),
            &Subnet::V4("192.168.10.0/23".parse().unwrap()),
        )
        .into_iter()
        .map(|item| item.code)
        .collect()
    }

    #[test]
    fn exact_allow_cannot_override_a_partial_block() {
        assert_eq!(check(vec![rule()]), ["FIREWALL_MATCH"]);
        let block = Rule {
            program: "Any".into(),
            action: "Block".into(),
            profile: "Public, Private".into(),
            ports: vec!["9000-9600".into()],
            remote: vec!["192.168.11.20-192.168.11.30".into()],
            ..rule()
        };
        assert_eq!(check(vec![rule(), block]), ["FIREWALL_BLOCK"]);
    }

    #[test]
    fn obsolete_rules_and_broad_grants_are_separate() {
        let old = Rule {
            program: r"D:\screen-bridge-host.exe".into(),
            ..rule()
        };
        let broad = Rule {
            ports: vec!["Any".into()],
            remote: vec!["LocalSubnet".into()],
            ..rule()
        };
        assert_eq!(
            check(vec![old, broad]),
            ["FIREWALL_OTHER_PATH", "FIREWALL_BROAD"]
        );
        let legacy = Rule {
            program: "Any".into(),
            profile: "Any".into(),
            remote: vec!["Any".into()],
            ..rule()
        };
        assert_eq!(check(vec![legacy]), ["FIREWALL_BROAD"]);
    }

    #[test]
    fn unrelated_rules_are_not_a_match() {
        let public = Rule {
            profile: "Public".into(),
            ..rule()
        };
        let other_ip = Rule {
            remote: vec!["10.1.1.0/24".into()],
            ..rule()
        };
        let other_local = Rule {
            local: vec!["192.168.11.46".into()],
            ..rule()
        };
        let other_interface = Rule {
            interfaces: vec!["Wi-Fi".into()],
            ..rule()
        };
        let other_port = Rule {
            ports: vec!["8554".into()],
            ..rule()
        };
        assert_eq!(
            check(vec![
                public,
                other_ip,
                other_local,
                other_interface,
                other_port
            ]),
            ["FIREWALL_MISSING"]
        );
        assert_eq!(
            check(vec![Rule {
                limited: true,
                ..rule()
            }]),
            ["FIREWALL_UNKNOWN"]
        );
    }
}
