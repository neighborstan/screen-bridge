//! Подготовка локальной копии встроенных приложений и библиотек GStreamer.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs::{self, File, Metadata};
use std::io::{self, Cursor, ErrorKind, Read};
use std::path::{Path, PathBuf};

use anyhow::{bail, ensure, Context, Result};
use sha2::{Digest, Sha256};
use zip::ZipArchive;

const REQUIRED: &[&str] = &[
    "bin/screen-bridge-host.exe",
    "bin/screen-bridge-viewer.exe",
    "bin/gstreamer-1.0-0.dll",
    "libexec/gstreamer-1.0/gst-plugin-scanner.exe",
    "config/host.example.toml",
    "config/viewer.example.toml",
];
const PLUGINS: &str = "lib/gstreamer-1.0";
const EMPTY_GIO: &str = "empty-gio-modules";
const MAX_COPIES: u8 = 8;
const MAX_UNPACKED: u64 = 1024 * 1024 * 1024;
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

type Archive<'a> = ZipArchive<Cursor<&'a [u8]>>;

/// Возвращает проверенный каталог с Host, Viewer и их библиотеками.
pub(crate) fn prepare(payload: &[u8], cache: &Path) -> Result<PathBuf> {
    let mut archive = ZipArchive::new(Cursor::new(payload)).context("Поврежден встроенный ZIP")?;
    let layout = Layout::inspect(&mut archive)?;
    let id = format!("{:x}", Sha256::digest(payload));
    let _lock =
        lock_cache(cache).with_context(|| format!("Не удалось открыть кеш {}", cache.display()))?;

    // Предыдущую копию может использовать другой процесс. Поврежденные и чужие
    // каталоги не исправляем на месте и не удаляем.
    for copy in 0..MAX_COPIES {
        let target = if copy == 0 {
            cache.join(&id)
        } else {
            cache.join(format!("{id}-{copy}"))
        };
        match fs::symlink_metadata(&target) {
            Ok(meta) => {
                if meta.is_dir() && !is_link(&meta) && layout.matches(&target, &mut archive)? {
                    return Ok(target);
                }
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {
                let staging = tempfile::Builder::new()
                    .prefix(".unpack-")
                    .tempdir_in(cache)?;
                layout.unpack(staging.path(), &mut archive)?;
                ensure!(
                    layout.has_exact_tree(staging.path())?,
                    "Состав распакованных файлов изменился"
                );
                fs::rename(staging.path(), &target)
                    .context("Не удалось сохранить распакованные файлы")?;
                let _ = staging.keep();
                return Ok(target);
            }
            Err(error) => return Err(error.into()),
        }
    }
    bail!(
        "В кеше {} нет исправной копии ScreenBridge. Проверьте содержимое папки",
        cache.display()
    )
}

fn is_link(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // В том числе точки подключения каталогов Windows (junction).
        meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    meta.is_symlink()
}

fn lock_cache(cache: &Path) -> Result<File> {
    ensure!(cache.is_absolute(), "Требуется полный путь к кешу");
    for dir in cache.ancestors().collect::<Vec<_>>().into_iter().rev() {
        let meta = match fs::symlink_metadata(dir) {
            Ok(meta) => meta,
            Err(error) if error.kind() == ErrorKind::NotFound => {
                match fs::create_dir(dir) {
                    Ok(()) => {}
                    Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                    Err(error) => return Err(error.into()),
                }
                fs::symlink_metadata(dir)?
            }
            Err(error) => return Err(error.into()),
        };
        ensure!(
            meta.is_dir() && !is_link(&meta),
            "Небезопасный путь к кешу {}",
            dir.display()
        );
    }

    let path = cache.join(".prepare.lock");
    match fs::symlink_metadata(&path) {
        Ok(meta) => ensure!(
            meta.is_file() && !is_link(&meta),
            "Неверный файл блокировки кеша"
        ),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let mut options = File::options();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_OPEN_REPARSE_POINT, разрешаем совместное чтение и запись без удаления.
        options.custom_flags(0x0020_0000).share_mode(0x0000_0003);
    }
    let file = options.open(path)?;
    ensure!(!is_link(&file.metadata()?), "Неверный файл блокировки кеша");
    file.lock()?;
    Ok(file)
}

struct Layout {
    files: BTreeMap<PathBuf, usize>,
    dirs: BTreeSet<PathBuf>,
}

impl Layout {
    fn inspect(archive: &mut Archive<'_>) -> Result<Self> {
        ensure!(
            !archive.has_duplicate_names(),
            "Повторяющиеся имена во встроенном ZIP"
        );
        ensure!(
            !archive.has_overlapping_entries()?,
            "Перекрывающиеся записи во встроенном ZIP"
        );
        let mut files = BTreeMap::new();
        let mut dirs = BTreeSet::from([PathBuf::from(EMPTY_GIO)]);
        let mut remaining = MAX_UNPACKED;
        for index in 0..archive.len() {
            let entry = archive.by_index_raw(index)?;
            let name = std::str::from_utf8(entry.name_raw())?;
            ensure!(
                entry.is_file()
                    && entry.external_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
                    && name.split('/').all(valid_component),
                "Недопустимая запись во встроенном ZIP"
            );
            let path = PathBuf::from(name);
            ensure!(
                !path.starts_with(EMPTY_GIO),
                "Каталог GIO должен быть пустым"
            );
            if REQUIRED.contains(&name) || path.parent() == Some(Path::new(PLUGINS)) {
                ensure!(entry.size() > 0, "Пустой файл во встроенном ZIP {name}");
            }
            remaining = remaining
                .checked_sub(entry.size())
                .context("Встроенный ZIP слишком велик")?;
            dirs.extend(
                path.ancestors()
                    .skip(1)
                    .filter(|p| !p.as_os_str().is_empty())
                    .map(Path::to_owned),
            );
            ensure!(
                files.insert(path, index).is_none(),
                "Повторяющийся путь во встроенном ZIP"
            );
        }
        let mut names = HashSet::new();
        for path in files.keys().chain(&dirs) {
            ensure!(
                names.insert(path.as_os_str().to_ascii_lowercase()),
                "Конфликт путей во встроенном ZIP"
            );
        }
        for name in REQUIRED {
            ensure!(
                files.contains_key(Path::new(name)),
                "Во встроенном ZIP нет {name}"
            );
        }
        ensure!(
            files
                .keys()
                .any(|path| path.parent() == Some(Path::new(PLUGINS))
                    && path
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("dll"))),
            "Во встроенном ZIP нет плагинов GStreamer"
        );
        Ok(Self { files, dirs })
    }

    fn unpack(&self, root: &Path, archive: &mut Archive<'_>) -> Result<()> {
        // BTreeSet перечисляет родителя раньше потомков. Каждый каталог и файл
        // создаем с нуля, не открывая существующие объекты для записи.
        for dir in &self.dirs {
            fs::create_dir(root.join(dir))?;
        }
        for (path, &index) in &self.files {
            let entry = archive.by_index(index)?;
            let size = entry.size();
            let mut file = File::create_new(root.join(path))?;
            let copied = io::copy(&mut entry.take(size + 1), &mut file)
                .with_context(|| format!("Не удалось распаковать {}", path.display()))?;
            ensure!(copied == size, "Поврежден файл {}", path.display());
        }
        Ok(())
    }

    fn has_exact_tree(&self, root: &Path) -> Result<bool> {
        let mut count = 0;
        let mut pending = vec![PathBuf::new()];
        while let Some(dir) = pending.pop() {
            for entry in fs::read_dir(root.join(&dir))? {
                let entry = entry?;
                let meta = entry.metadata()?;
                let path = dir.join(entry.file_name());
                if is_link(&meta) {
                    return Ok(false);
                }
                if meta.is_dir() && self.dirs.contains(&path) {
                    pending.push(path);
                } else if !meta.is_file() || !self.files.contains_key(&path) {
                    return Ok(false);
                }
                count += 1;
            }
        }
        Ok(count == self.dirs.len() + self.files.len())
    }

    fn matches(&self, root: &Path, archive: &mut Archive<'_>) -> Result<bool> {
        if !self.has_exact_tree(root)? {
            return Ok(false);
        }
        // Проверяем содержимое непосредственно по встроенным байтам, даже если
        // при подмене сохранились размер, время изменения и контрольная сумма ZIP.
        let mut expected = vec![0; 65536];
        let mut actual = vec![0; 65536];
        for (path, &index) in &self.files {
            let mut entry = archive.by_index(index)?;
            let mut file = File::open(root.join(path))?;
            let size = entry.size();
            if file.metadata()?.len() != size {
                return Ok(false);
            }
            let mut compared = 0;
            loop {
                let len = entry.read(&mut expected)?;
                if len == 0 {
                    break;
                }
                compared += len as u64;
                ensure!(compared <= size, "Поврежден файл {}", path.display());
                file.read_exact(&mut actual[..len])?;
                if expected[..len] != actual[..len] {
                    return Ok(false);
                }
            }
            ensure!(compared == size, "Поврежден файл {}", path.display());
        }
        Ok(true)
    }
}

fn valid_component(part: &str) -> bool {
    // Имена внутреннего пакета ограничены ASCII. Среди прочего отбрасываем
    // разделители Windows, альтернативные потоки NTFS и короткие имена с "~".
    if part.is_empty()
        || part.ends_with(['.', ' '])
        || !part
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._ +()@-".contains(&b))
    {
        return false;
    }
    let stem = part
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    let device = matches!(stem.as_str(), "CON" | "NUL" | "PRN" | "AUX")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit());
    !device
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::sync::Barrier;
    use std::thread;

    use tempfile::tempdir;
    use zip::write::SimpleFileOptions;
    use zip::ZipWriter;

    use super::*;

    const PLUGIN: &str = "lib/gstreamer-1.0/plugin.dll";

    fn package(names: &[&str]) -> Vec<u8> {
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        for &name in names {
            writer
                .start_file(name, SimpleFileOptions::default())
                .unwrap();
            writer.write_all(name.as_bytes()).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    fn complete() -> Vec<u8> {
        package(&[REQUIRED, &[PLUGIN]].concat())
    }

    #[test]
    fn reuse_complete_copy_and_keep_different_versions_separate() {
        // Given
        let temp = tempdir().unwrap();
        let cache = temp.path().join("Кеш с пробелами").join("runtime");
        let payload = complete();
        let next = package(&[REQUIRED, &[PLUGIN, "bin/new.dll"]].concat());

        // When
        let first = prepare(&payload, &cache).unwrap();
        let reused = prepare(&payload, &cache).unwrap();
        let second = prepare(&next, &cache).unwrap();

        // Then
        assert_eq!(first, cache.join(format!("{:x}", Sha256::digest(&payload))));
        assert_eq!(reused, first);
        assert_ne!(first, second);
        assert!(second.join("bin/new.dll").is_file());
        assert_eq!(fs::read(first.join(PLUGIN)).unwrap(), PLUGIN.as_bytes());
        assert_eq!(fs::read_dir(first.join(EMPTY_GIO)).unwrap().count(), 0);
    }

    #[test]
    fn rebuild_without_overwriting_incomplete_modified_or_extra_files() {
        // Given
        let cache = tempdir().unwrap();
        let payload = complete();
        let first = prepare(&payload, cache.path()).unwrap();
        let changed = vec![b'X'; PLUGIN.len()];
        fs::write(first.join(PLUGIN), &changed).unwrap();

        // When
        let second = prepare(&payload, cache.path()).unwrap();
        fs::remove_dir(second.join(EMPTY_GIO)).unwrap();
        let third = prepare(&payload, cache.path()).unwrap();
        fs::write(third.join("bin/extra.dll"), b"keep").unwrap();
        let fourth = prepare(&payload, cache.path()).unwrap();
        fs::remove_file(fourth.join(REQUIRED[0])).unwrap();
        let restored = prepare(&payload, cache.path()).unwrap();

        // Then
        assert_eq!(fs::read(first.join(PLUGIN)).unwrap(), changed);
        assert!(!second.join(EMPTY_GIO).exists());
        assert_eq!(fs::read(third.join("bin/extra.dll")).unwrap(), b"keep");
        assert!(!fourth.join(REQUIRED[0]).exists());
        assert_eq!(fs::read(restored.join(PLUGIN)).unwrap(), PLUGIN.as_bytes());
        assert!(restored.join(REQUIRED[0]).is_file());
        assert_eq!(prepare(&payload, cache.path()).unwrap(), restored);
    }

    #[test]
    fn reject_invalid_zip_and_missing_components() {
        let cache = tempdir().unwrap();
        assert!(prepare(b"broken", cache.path()).is_err());
        assert!(prepare(&package(REQUIRED), cache.path()).is_err());
        for &name in REQUIRED {
            let mut names = REQUIRED.to_vec();
            names.retain(|entry| *entry != name);
            names.push(PLUGIN);
            assert!(prepare(&package(&names), cache.path()).is_err(), "{name}");
        }
        assert_eq!(fs::read_dir(cache.path()).unwrap().count(), 0);
    }

    #[test]
    fn interrupted_unpack_does_not_publish_partial_copy() {
        // Given
        let cache = tempdir().unwrap();
        let mut writer = ZipWriter::new_append(Cursor::new(complete())).unwrap();
        let options =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        writer.start_file("z-last.txt", options).unwrap();
        writer.write_all(b"original").unwrap();
        let mut payload = writer.finish().unwrap().into_inner();
        let offset = Archive::new(Cursor::new(&payload))
            .unwrap()
            .by_name("z-last.txt")
            .unwrap()
            .data_start()
            .unwrap();
        payload[offset as usize] ^= 1;

        // When
        let result = prepare(&payload, cache.path());

        // Then
        assert!(result.is_err());
        assert!(fs::read_dir(cache.path())
            .unwrap()
            .all(|e| e.unwrap().file_name() == ".prepare.lock"));
        assert!(prepare(&complete(), cache.path()).is_ok());
    }

    #[test]
    fn leave_unrelated_files_in_cache_alone() {
        let cache = tempdir().unwrap();
        let payload = complete();
        let occupied = cache.path().join(format!("{:x}", Sha256::digest(&payload)));
        fs::write(&occupied, b"preserve").unwrap();

        let restored = prepare(&payload, cache.path()).unwrap();

        assert!(restored.join(PLUGIN).is_file());
        assert_eq!(fs::read(occupied).unwrap(), b"preserve");
    }

    #[test]
    fn reject_traversal_windows_aliases_and_collisions_before_extraction() {
        let cache = tempdir().unwrap();
        for invalid in [
            "../escape",
            "/absolute",
            "bin/../escape",
            "bin//a",
            "bin/./a",
            "C:/file",
            r"bin\file",
            "bin/x:stream",
            "bin/COM1.dll",
            "bin/nul",
            "bin/alias.",
            "bin/alias ",
            "bin/SHORT~1",
            "bin/GSTREAMER-1.0-0.dll",
            "bin",
            "empty-gio-modules/sidecar.dll",
        ] {
            let payload = package(&[REQUIRED, &[PLUGIN, invalid]].concat());
            assert!(prepare(&payload, cache.path()).is_err(), "{invalid}");
        }
        assert_eq!(fs::read_dir(cache.path()).unwrap().count(), 0);
    }

    #[test]
    fn reject_archived_symlink() {
        // Given
        let cache = tempdir().unwrap();
        let mut writer = ZipWriter::new_append(Cursor::new(complete())).unwrap();
        writer
            .add_symlink("bin/link", "../config", SimpleFileOptions::default())
            .unwrap();
        let payload = writer.finish().unwrap().into_inner();

        // When / Then
        assert!(prepare(&payload, cache.path()).is_err());
        assert_eq!(fs::read_dir(cache.path()).unwrap().count(), 0);
    }

    #[test]
    fn concurrent_launches_share_one_copy() {
        let temp = tempdir().unwrap();
        let cache = temp.path().join("cache");
        let payload = complete();
        let barrier = Barrier::new(4);
        thread::scope(|scope| {
            let threads: Vec<_> = (0..4)
                .map(|_| {
                    scope.spawn(|| {
                        barrier.wait();
                        prepare(&payload, &cache).unwrap()
                    })
                })
                .collect();
            let paths: HashSet<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
            assert_eq!(paths.len(), 1);
        });
    }
}
