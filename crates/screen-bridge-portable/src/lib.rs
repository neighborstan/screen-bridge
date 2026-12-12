//! Выбор сети и явное согласие владельца экрана. Общая часть обоих окон.
#![warn(missing_docs)]

mod access;

use anyhow::{ensure, Result};
use if_addrs::{IfAddr, IfOperStatus};
use ipnet::Ipv4Net;
use native_windows_gui as nwg;
use std::net::Ipv4Addr;
use std::sync::mpsc;

pub use access::authorize;

/// Пары из названия интерфейса и IPv4 с фактической длиной префикса.
pub fn interfaces() -> Result<Vec<(String, Ipv4Net)>> {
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

/// Подсеть для показа должна целиком находиться в частном диапазоне IPv4.
pub fn is_home_network(net: Ipv4Net) -> bool {
    net.network().is_private() && net.broadcast().is_private() && net.prefix_len() < 32
}

/// Запрос подтверждения от рабочего потока. При закрытии окна запрос отклоняется.
pub struct Confirmation {
    text: String,
    answer: mpsc::Sender<bool>,
}

impl Confirmation {
    fn request(text: String, prompt: impl FnOnce(Self)) -> Result<()> {
        let (answer, response) = mpsc::channel();
        prompt(Self { text, answer });
        ensure!(
            response.recv() == Ok(true),
            "Настройка отменена. Доступ не изменен."
        );
        Ok(())
    }

    /// Показывает точные параметры действия на основном потоке окна.
    pub fn show(self, window: &nwg::Window) {
        let answer = nwg::modal_message(
            window,
            &nwg::MessageParams {
                title: "ScreenBridge - Домашняя сеть",
                content: &self.text,
                buttons: nwg::MessageButtons::OkCancel,
                icons: nwg::MessageIcons::Warning,
            },
        );
        let _ = self.answer.send(answer == nwg::MessageChoice::Ok);
    }
}
