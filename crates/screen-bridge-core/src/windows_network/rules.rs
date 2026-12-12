use super::{finding, same_program, Finding, Ipv4Addr, Ipv4Net, Level, Network, Path, Subnet};
use super::{Permission, Snapshot};
use serde::Deserialize;

#[derive(Deserialize)]
pub(super) struct Rule {
    named: bool,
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

fn contains_port(value: &str, port: u16) -> Option<bool> {
    if let Some((start, end)) = value.split_once('-') {
        let (a, b) = (start.parse::<u16>().ok()?, end.parse::<u16>().ok()?);
        return (a <= b).then(|| (a..=b).contains(&port));
    }
    Some(value == "Any" || value.parse::<u16>().ok()? == port)
}

fn addresses(value: &str, lan: Ipv4Net) -> Option<(Ipv4Addr, Ipv4Addr)> {
    if let Some((start, end)) = value.split_once('-') {
        let (a, b) = (start.parse().ok()?, end.parse().ok()?);
        return (a <= b).then_some((a, b));
    }
    if let Ok(ip) = value.parse::<Ipv4Addr>() {
        return Some((ip, ip));
    }
    if let Some((ip, mask)) = value.split_once('/').filter(|(_, mask)| mask.contains('.')) {
        let net = Ipv4Net::with_netmask(ip.parse().ok()?, mask.parse().ok()?).ok()?;
        return Some((net.network(), net.broadcast()));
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
        let mut matched = false;
        if self.ports.is_empty()
            || self.program.is_empty()
            || !matches!(self.protocol.as_str(), "TCP" | "6" | "Any")
        {
            return Match::Limited;
        }
        for item in &self.ports {
            let Some(applies) = contains_port(item, port) else {
                return Match::Limited;
            };
            matched |= applies;
        }
        if !matched {
            return Match::Unrelated;
        }
        // В снимке остаются только пути к Host и правила для всех программ.
        if self.program != "Any" && !same_program(&self.program, program) {
            if !Path::new(&self.program).is_absolute() || self.program.contains(['%', '*', '?']) {
                return Match::Limited;
            }
            return Match::OtherPath;
        }
        if self.local.is_empty()
            || self.remote.is_empty()
            || self.interfaces.is_empty()
            || self
                .interfaces
                .iter()
                .any(|s| s.is_empty() || s.contains(['?', '*']))
            || self
                .profile
                .split(',')
                .any(|p| !matches!(p.trim(), "Any" | "Private" | "Public" | "Domain"))
        {
            return Match::Limited;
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
        let mut exact_local = true;
        for value in &self.local {
            let Some((a, b)) = addresses(value, lan) else {
                return Match::Limited;
            };
            local |= (a..=b).contains(&ip);
            exact_local &= a == ip && b == ip;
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
            || !exact_local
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

pub(super) fn permission(
    snapshot: &Snapshot,
    network: &Network,
    ip: Ipv4Addr,
    port: u16,
    program: &Path,
    subnet: &Subnet,
) -> Result<Permission, Finding> {
    let review = "Проверьте входящие правила Host в брандмауэре Windows.";
    let unknown = || {
        finding(
            Level::Unknown,
            "FIREWALL_UNKNOWN",
            "Нет полных данных о правилах брандмауэра Windows.",
            review,
        )
    };
    let mut permission = Permission::Missing;
    let mut limited = false;
    let mut exact_named = 0;
    for rule in snapshot.rules.as_ref().ok_or_else(unknown)? {
        match rule.classify(network, ip, port, program, subnet) {
            Match::Block => {
                return Err(finding(
                    Level::Error,
                    "FIREWALL_BLOCK",
                    format!(
                        "Правило Windows блокирует TCP {port} для части адресов или всей сети."
                    ),
                    review,
                ))
            }
            Match::Limited => limited = true,
            Match::Broad => permission = Permission::Broad,
            Match::Allow => {
                exact_named += usize::from(rule.named);
                if permission != Permission::Broad {
                    permission = Permission::Allowed;
                }
            }
            Match::OtherPath | Match::Unrelated => {}
        }
    }
    if snapshot.restricted == Some(true) {
        return Err(finding(
            Level::Error,
            "FIREWALL_POLICY",
            "Политика Windows ограничивает входящие подключения или применение локальных правил.",
            "Обратитесь к администратору сети.",
        ));
    }
    if limited || snapshot.restricted.is_none() || snapshot.labels.is_none() {
        return Err(unknown());
    }
    // Учитываются также выключенные, исходящие и не попавшие в выборку правила.
    if snapshot.labels != Some(exact_named) || exact_named > 1 {
        return Err(finding(
            Level::Error,
            "FIREWALL_CONFLICT",
            "Имя правила Host уже используется с другими параметрами или повторяется.",
            review,
        ));
    }
    Ok(permission)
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
            format!("Правило для TCP {port} шире выбранных ограничений по программе, адресу, порту, профилю или подсети."),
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
            named: false,
            program: HOST.into(),
            profile: "Private".into(),
            action: "Allow".into(),
            protocol: "TCP".into(),
            ports: vec!["9554".into()],
            interfaces: vec!["Any".into()],
            local: vec!["192.168.11.45".into()],
            remote: vec!["192.168.10.0/23".into()],
            limited: false,
        }
    }

    fn check(rules: Vec<Rule>) -> Vec<&'static str> {
        let adapter = Network {
            id: "adapter-test".into(),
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

    fn access(rules: Vec<Rule>, labels: usize) -> Result<Permission, &'static str> {
        let network = Network {
            id: "adapter-network".into(),
            alias: "Wi-Fi".into(),
            prefix: 23,
            profile: "Private".into(),
        };
        let snapshot = Snapshot {
            labels: Some(labels),
            restricted: Some(false),
            rules: Some(rules),
            ..Default::default()
        };
        permission(
            &snapshot,
            &network,
            Ipv4Addr::new(192, 168, 11, 45),
            9554,
            Path::new(HOST),
            &Subnet::V4("192.168.10.0/23".parse().unwrap()),
        )
        .map_err(|e| e.code)
    }

    #[test]
    fn permission_requires_complete_program_port_and_address_filters() {
        let named = Rule {
            named: true,
            remote: vec!["192.168.10.0/255.255.254.0".into()],
            ..rule()
        };
        assert_eq!(access(vec![named], 1), Ok(Permission::Allowed));
        let broad = Rule {
            local: vec!["Any".into()],
            ..rule()
        };
        assert_eq!(access(vec![broad, rule()], 0), Ok(Permission::Broad));
        for ambiguous in [
            Rule {
                program: "unknown".into(),
                ..rule()
            },
            Rule {
                ports: vec!["9554".into(), "unknown".into()],
                ..rule()
            },
            Rule {
                interfaces: vec!["Wi-*".into()],
                ..rule()
            },
            Rule {
                local: vec![],
                ..rule()
            },
            Rule {
                remote: vec!["192.168.11.0/24".into()],
                ..rule()
            },
            Rule {
                limited: true,
                ..rule()
            },
        ] {
            assert_eq!(access(vec![ambiguous, rule()], 0), Err("FIREWALL_UNKNOWN"));
        }
    }

    #[test]
    fn block_wins_over_broad_rule_and_name_collision() {
        let stale = || Rule {
            named: true,
            program: r"D:\old\screen-bridge-host.exe".into(),
            ..rule()
        };
        assert_eq!(access(vec![stale()], 1), Err("FIREWALL_CONFLICT"));
        assert_eq!(
            access(
                vec![Rule {
                    named: true,
                    ..rule()
                }],
                2
            ),
            Err("FIREWALL_CONFLICT")
        );
        let broad = Rule {
            program: "Any".into(),
            ..rule()
        };
        let block = Rule {
            action: "Block".into(),
            ..rule()
        };
        assert_eq!(
            access(vec![broad, stale(), block], 1),
            Err("FIREWALL_BLOCK")
        );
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
