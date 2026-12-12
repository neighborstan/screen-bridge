//! Подготовка локальной копии встроенных приложений и библиотек GStreamer.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs::{self, File, Metadata, TryLockError};
use std::io::{self, Cursor, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{ensure, Context, Result};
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
const MAX_UNPACKED: u64 = 1024 * 1024 * 1024;
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

type Archive<'a> = ZipArchive<Cursor<&'a [u8]>>;

mod cache;

use cache::{lock_file, pin, publish, Tree, STAMP};

/// Путь остается закреплен за этой версией, пока открыто хотя бы одно окно.
#[derive(Debug)]
pub(crate) struct Prepared {
    root: PathBuf,
    _active: File,
    tree: Tree,
}

impl AsRef<Path> for Prepared {
    fn as_ref(&self) -> &Path {
        &self.root
    }
}

impl Prepared {
    /// Перед запуском роли проверяет, не добавился ли файл в закрепленный комплект.
    pub(crate) fn verify_layout(&self) -> Result<()> {
        let current = Tree::open(&self.root).with_context(|| damaged(&self.root))?;
        ensure!(self.tree.same_layout(&current), "{}", damaged(&self.root));
        Ok(())
    }
}

/// Проверяет комплект перед запуском. Обновляет только свободный и целый current.
pub(crate) fn prepare(payload: &[u8], cache: &Path) -> Result<Prepared> {
    let mut archive = ZipArchive::new(Cursor::new(payload)).context("Поврежден встроенный ZIP")?;
    let layout = Layout::inspect(&mut archive)?;
    let id: [u8; 32] = Sha256::digest(payload).into();
    let _lock =
        lock_cache(cache).with_context(|| format!("Не удалось открыть кеш {}", cache.display()))?;
    let active = lock_file(&cache.join(".active.lock"))?;
    let root = cache.join("current");

    let existing = match fs::symlink_metadata(&root) {
        Ok(meta) => {
            ensure!(
                meta.is_dir() && !is_link(&meta),
                "Небезопасный путь {}",
                root.display()
            );
            Some(Tree::read_stamp(&root).with_context(|| damaged(&root))?)
        }
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };

    let mut verified = None;
    if existing.as_ref().is_none_or(|stamp| stamp[..32] != id) {
        active
            .try_lock()
            .context("Закройте все открытые окна ScreenBridge перед сменой версии")?;
        let previous = if let Some(old) = &existing {
            // Отпечаток разрешает только перенос старой версии. Для запуска всегда
            // сверяем каждый файл с содержимым встроенного ZIP.
            let mut previous = Tree::open(&root).with_context(|| damaged(&root))?;
            ensure!(
                previous
                    .check(&old[..32], None)
                    .with_context(|| damaged(&root))?
                    == *old,
                "{}",
                damaged(&root)
            );
            Some(previous)
        } else {
            None
        };
        let staging = tempfile::Builder::new()
            .prefix(".unpack-")
            .tempdir_in(cache)?
            .keep();
        layout.unpack(&staging, &mut archive)?;
        let mut tree = Tree::open(&staging)?;
        let stamp = tree.check(&id, Some((&layout, &mut archive)))?;
        File::create_new(staging.join(STAMP))?.write_all(&stamp)?;
        if let Some(old) = &previous {
            ensure!(old.same_layout(&Tree::open(&root)?), "{}", damaged(&root));
        }
        drop(tree);
        drop(previous);
        publish(cache, &staging, &root, existing.is_some())?;
        verified = Some(stamp);
        // .prepare.lock исключает второй запуск между отпусканием и захватом блокировки.
        active.unlock()?;
    }
    active
        .try_lock_shared()
        .context("Кеш ScreenBridge занят обновлением")?;
    let mut tree = Tree::open(&root).with_context(|| damaged(&root))?;
    // При первой распаковке уже сверили staging с ZIP. После переноса
    // сравниваем отпечаток с тем, который остался в памяти до переименования.
    let expected = if let Some(stamp) = verified {
        ensure!(tree.check(&id, None)? == stamp, "{}", damaged(&root));
        stamp
    } else {
        tree.check(&id, Some((&layout, &mut archive)))
            .with_context(|| damaged(&root))?
    };
    ensure!(Tree::read_stamp(&root)? == expected, "{}", damaged(&root));
    Ok(Prepared {
        root,
        _active: active,
        tree,
    })
}

fn damaged(path: &Path) -> String {
    format!(
        "Не удалось подтвердить целостность {}. Закройте ScreenBridge и проверьте содержимое папки",
        path.display()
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

    let file = lock_file(&cache.join(".prepare.lock"))?;
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(error) => {
                return Err(error).context("Не удалось дождаться подготовки другого окна")
            }
        }
    }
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
                !path.starts_with(EMPTY_GIO)
                    && !name
                        .split('/')
                        .next()
                        .is_some_and(|s| s.eq_ignore_ascii_case(STAMP)),
                "Служебное имя во встроенном ZIP"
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
        let mut directories = vec![pin(root, true)?];
        for dir in &self.dirs {
            let path = root.join(dir);
            fs::create_dir(&path)?;
            directories.push(pin(&path, true)?);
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
    fn version_change_waits_for_every_window_and_preserves_the_host_path() {
        let temp = tempdir().unwrap();
        let cache = temp.path().join("Кеш с пробелами").join("runtime");
        let payload = complete();
        let next = package(&[REQUIRED, &[PLUGIN, "bin/new.dll"]].concat());

        let first = prepare(&payload, &cache).unwrap();
        let reused = prepare(&payload, &cache).unwrap();
        let path = first.as_ref().join(REQUIRED[0]);
        assert_eq!(path, cache.join("current").join(REQUIRED[0]));
        assert_eq!(reused.as_ref(), first.as_ref());
        assert_eq!(fs::read_dir(&cache).unwrap().count(), 3); // current и две блокировки.
        assert!(prepare(&next, &cache)
            .unwrap_err()
            .to_string()
            .contains("Закройте"));
        drop(first);
        assert!(prepare(&next, &cache).is_err());
        assert!(!reused.as_ref().join("bin/new.dll").exists());
        drop(reused);

        let second = prepare(&next, &cache).unwrap();
        assert_eq!(second.as_ref().join(REQUIRED[0]), path);
        assert!(second.as_ref().join("bin/new.dll").is_file());
        assert_eq!(fs::read_dir(&cache).unwrap().count(), 4);
        assert!(fs::read_dir(cache).unwrap().any(|entry| {
            let path = entry.unwrap().path();
            path.join("current").join(PLUGIN).is_file()
        }));
    }

    #[test]
    fn modified_runtime_is_never_replaced_or_executed() {
        let payload = complete();
        let next = package(&[REQUIRED, &[PLUGIN, "bin/new.dll"]].concat());
        for path in [PLUGIN, STAMP, EMPTY_GIO, "bin/extra.dll", REQUIRED[0]] {
            let cache = tempdir().unwrap();
            let root = prepare(&payload, cache.path()).unwrap().as_ref().to_owned();
            let target = root.join(path);
            match path {
                EMPTY_GIO => fs::remove_dir(&target).unwrap(),
                STAMP => fs::write(&target, [0; 64]).unwrap(),
                PLUGIN => fs::write(&target, vec![b'X'; PLUGIN.len()]).unwrap(),
                "bin/extra.dll" => fs::write(&target, b"keep").unwrap(),
                _ => fs::remove_file(&target).unwrap(),
            }
            let before = fs::read(&target).ok();
            assert!(prepare(&payload, cache.path()).is_err());
            assert!(prepare(&next, cache.path()).is_err());
            assert!(!root.join("bin/new.dll").exists());
            assert_eq!(fs::read(&target).ok(), before);
        }
    }

    #[test]
    fn publishing_error_restores_the_original_current() {
        let cache = tempdir().unwrap();
        let payload = complete();
        let root = prepare(&payload, cache.path()).unwrap().as_ref().to_owned();
        assert!(publish(cache.path(), &cache.path().join("missing"), &root, true).is_err());
        assert!(root.join(PLUGIN).is_file());
        assert!(prepare(&payload, cache.path()).is_ok());
    }

    #[test]
    fn unrecognized_current_and_nonempty_lock_are_preserved() {
        for name in ["current", ".prepare.lock", ".active.lock"] {
            let cache = tempdir().unwrap();
            let path = cache.path().join(name);
            fs::write(&path, "keep").unwrap();
            assert!(prepare(&complete(), cache.path()).is_err());
            assert_eq!(fs::read_to_string(path).unwrap(), "keep");
        }
    }

    #[cfg(windows)]
    #[test]
    fn running_window_pins_the_host_and_stamp_against_replacement() {
        let cache = tempdir().unwrap();
        let active = prepare(&complete(), cache.path()).unwrap();
        for name in [REQUIRED[0], STAMP] {
            let path = active.as_ref().join(name);
            assert!(fs::write(&path, "changed").is_err());
            assert!(fs::remove_file(path).is_err());
        }
        active.verify_layout().unwrap();
        fs::write(active.as_ref().join("bin/added.dll"), b"keep").unwrap();
        assert!(active.verify_layout().is_err());
        drop(active);
        for name in [REQUIRED[0], STAMP] {
            File::options()
                .write(true)
                .open(cache.path().join("current").join(name))
                .unwrap();
        }
        cache.close().unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn pinned_windows_executable_can_start() {
        use std::os::windows::process::CommandExt;

        // Запускаем только список тестов этого бинарника, без открытия приложения.
        let exe = std::env::current_exe().unwrap();
        let _guard = pin(&exe, false).unwrap();
        let listed = std::process::Command::new(&exe)
            .arg("--list")
            .creation_flags(0x0800_0000)
            .output()
            .unwrap();
        assert!(listed.status.success());
        assert!(
            String::from_utf8_lossy(&listed.stdout).contains("pinned_windows_executable_can_start")
        );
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
        assert!(!cache.path().join("current").exists());
        assert!(prepare(&complete(), cache.path()).is_ok());
        assert!(prepare(&payload, cache.path()).is_err());
        assert!(cache.path().join("current").join(PLUGIN).is_file());
        assert!(prepare(&complete(), cache.path()).is_ok());
    }

    #[test]
    fn leave_unrelated_files_in_cache_alone() {
        let cache = tempdir().unwrap();
        let payload = complete();
        let occupied = cache.path().join(format!("{:x}", Sha256::digest(&payload)));
        fs::create_dir(&occupied).unwrap();
        let legacy = occupied.join("old.txt");
        fs::write(&legacy, b"preserve").unwrap();

        let restored = prepare(&payload, cache.path()).unwrap();

        assert!(restored.as_ref().join(PLUGIN).is_file());
        assert_eq!(fs::read(legacy).unwrap(), b"preserve");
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
            STAMP,
            ".ScreenBridge-v1/extra.dll",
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
            let copies: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
            let paths: HashSet<_> = copies.iter().map(AsRef::as_ref).collect();
            assert_eq!(paths.len(), 1);
        });
    }
}
