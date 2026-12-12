//! Только явное копирование и вставка приглашения в локальном окне.

use anyhow::{bail, Context, Result};
use clipboard_win::{formats::CF_UNICODETEXT, options::NoClear, raw, Clipboard};
use native_windows_gui::Window;

const BUSY: &str = "Буфер обмена недоступен. Повторите попытку.";
const INVALID: &str = "Скопируйте сообщение с IP и ключом целиком и повторите вставку.";

fn open(window: &Window) -> Result<Clipboard> {
    let owner = window.handle.hwnd().context(BUSY)?;
    Clipboard::new_attempts_for(owner.cast(), 10)
        .ok()
        .context(BUSY)
}

pub(super) fn write(window: &Window, text: &str) -> Result<()> {
    let private = raw::register_format("ExcludeClipboardContentFromMonitorProcessing")
        .context("Не удалось исключить ключ из истории Windows. Копирование отменено.")?;
    let _clipboard = open(window)?;
    // Сначала исключаем запись из истории и облачной синхронизации Windows.
    // Обе записи делаем под одной блокировкой, без повторного очищения.
    raw::empty().ok().context(BUSY)?;
    raw::set_without_clear(private.get(), &[1])
        .ok()
        .context(BUSY)?;
    raw::set_string_with(text, NoClear).ok().context(BUSY)
}

pub(super) fn read(window: &Window) -> Result<String> {
    let _clipboard = open(window)?;
    // Читаем максимум 256 кодовых единиц, даже если скопирован большой документ.
    let mut buffer = [0; 512];
    let len = raw::get(CF_UNICODETEXT, &mut buffer)
        .ok()
        .context(INVALID)?;
    decode(&buffer[..len])
}

fn decode(bytes: &[u8]) -> Result<String> {
    let mut units = Vec::new();
    for pair in bytes.chunks_exact(2) {
        let unit = u16::from_le_bytes([pair[0], pair[1]]);
        if unit == 0 {
            return String::from_utf16(&units).ok().context(INVALID);
        }
        units.push(unit);
    }
    // Не принимаем обрезанный префикс длинного сообщения за приглашение.
    bail!(INVALID)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unicode_text_ends_at_the_first_terminator_and_requires_it() {
        let text = "ScreenBridge\u{a0}127.0.0.1";
        let mut bytes: Vec<_> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert!(decode(&bytes).is_err());
        bytes.extend([0, 0, 42, 0]);
        assert_eq!(decode(&bytes).unwrap(), text);
        assert!(decode(&[0x00, 0xd8, 0, 0]).is_err());
        assert!(decode(&[0]).is_err());
    }
}
