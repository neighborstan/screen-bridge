//! Один процесс проверяет профиль, пока Host удерживает канал stdin открытым.

use std::io::Read;
use std::process::{Child, Stdio};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    mpsc, Arc,
};
use std::time::{Duration, Instant};

use super::{finding, powershell, Finding, Ipv4Addr, Level, NetworkIdentity};

const DEADLINE: Duration = Duration::from_secs(8);

/// Наблюдение за выбранным частным профилем. Освобождение останавливает проверку.
pub struct NetworkWatch {
    child: Child,
    started: Instant,
    last: Arc<AtomicU64>,
}

impl NetworkWatch {
    /// Быстро проверяет, продолжает ли Windows подтверждать тот же профиль.
    pub fn unchanged(&self) -> bool {
        let last = self.last.load(Ordering::Acquire);
        fresh(last, self.started.elapsed())
    }
}

fn fresh(last: u64, elapsed: Duration) -> bool {
    last != 0 && elapsed.as_millis() < (last - 1) as u128 + DEADLINE.as_millis()
}

impl Drop for NetworkWatch {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn changed() -> Finding {
    finding(
        Level::Error,
        "NETWORK_CHANGED",
        "Не удалось подтвердить прежнюю частную сеть.",
        "Проверьте выбранное подключение и повторите запуск Host.",
    )
}

/// Подтверждает сеть до запуска Host и следит за ее состоянием до остановки.
pub fn watch_private_network(
    ip: Ipv4Addr,
    expected: &NetworkIdentity,
) -> Result<NetworkWatch, Finding> {
    if !ip.is_private() || expected.id.is_empty() {
        return Err(changed());
    }
    let child = powershell(ip, 0, "Watch", "")
        .ok_or_else(changed)?
        .env("SCREENBRIDGE_CHECK_ID", &expected.id)
        .env("SCREENBRIDGE_CHECK_ALIAS", &expected.alias)
        .env("SCREENBRIDGE_CHECK_PREFIX", expected.prefix.to_string())
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|_| changed())?;
    let started = Instant::now();
    let last = Arc::new(AtomicU64::new(0));
    let mut watch = NetworkWatch {
        child,
        started,
        last: last.clone(),
    };
    let output = watch.child.stdout.take().ok_or_else(changed)?;
    let (send, receive) = mpsc::channel();
    std::thread::Builder::new()
        .spawn(move || observe(output, send, &last, started))
        .map_err(|_| changed())?;
    receive.recv_timeout(DEADLINE).map_err(|_| changed())?;
    watch.unchanged().then_some(watch).ok_or_else(changed)
}

fn observe(mut output: impl Read, send: mpsc::Sender<()>, last: &AtomicU64, started: Instant) {
    let mut first = Some(send);
    let mut previous = started;
    let mut line = [0; 3];
    while output.read_exact(&mut line).is_ok() && &line == b"1\r\n" && previous.elapsed() < DEADLINE
    {
        previous = Instant::now();
        // Ноль зарезервирован для потери канала. Пропущенный срок необратим.
        last.store(started.elapsed().as_millis() as u64 + 1, Ordering::Release);
        if let Some(first) = first.take() {
            let _ = first.send(());
        }
    }
    last.store(0, Ordering::Release);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_confirmation_after_timeout_bad_response_or_eof() {
        assert!(fresh(1, Duration::from_millis(7999)));
        assert!(!fresh(1, DEADLINE));
        for (input, elapsed, confirmed) in [
            ("1\r\n1\r\n", Duration::ZERO, true),
            ("0\r\n1\r\n", Duration::ZERO, false),
            ("1\r\n", DEADLINE, false),
        ] {
            let (send, receive) = mpsc::channel();
            let last = AtomicU64::new(0);
            observe(input.as_bytes(), send, &last, Instant::now() - elapsed);
            assert_eq!(receive.try_recv().is_ok(), confirmed);
            assert!(!fresh(last.load(Ordering::Acquire), Duration::ZERO));
        }
    }
}
