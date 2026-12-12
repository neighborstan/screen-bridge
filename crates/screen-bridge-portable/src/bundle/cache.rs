//! Защита открытого комплекта и смена версии без записи поверх его файлов.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{bail, ensure, Context, Result};
use sha2::{Digest, Sha256};

use super::{is_link, valid_component, Archive, Layout, MAX_UNPACKED};

pub(super) const STAMP: &str = ".screenbridge-v1";

pub(super) fn lock_file(path: &Path) -> Result<File> {
    let mut options = File::options();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ | FILE_SHARE_WRITE.
        options.custom_flags(0x0020_0000).share_mode(3);
    }
    let file = options.open(path)?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && !is_link(&meta) && meta.len() == 0,
        "Неверный файл блокировки кеша"
    );
    Ok(file)
}

// Удерживаем файлы открытыми без разрешения на запись и удаление. Открытый
// каталог с FILE_FLAG_BACKUP_SEMANTICS защищает его имя от замены на junction.
pub(super) fn pin(path: &Path, directory: bool) -> Result<File> {
    let mut options = File::options();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options
            .custom_flags(0x0020_0000 | 0x0200_0000)
            .share_mode(if directory { 3 } else { 1 });
    }
    let file = options.open(path)?;
    let meta = file.metadata()?;
    ensure!(
        !is_link(&meta)
            && if directory {
                meta.is_dir()
            } else {
                meta.is_file()
            },
        "Недопустимый объект кеша"
    );
    Ok(file)
}

#[derive(Debug)]
pub(super) struct Tree {
    dirs: BTreeSet<PathBuf>,
    files: BTreeMap<PathBuf, File>,
    _pins: Vec<File>,
}

impl Tree {
    pub(super) fn same_layout(&self, other: &Self) -> bool {
        self.dirs == other.dirs && self.files.keys().eq(other.files.keys())
    }

    pub(super) fn read_stamp(root: &Path) -> Result<[u8; 64]> {
        let mut stamp = [0; 64];
        let mut file = pin(&root.join(STAMP), false)?;
        ensure!(
            file.metadata()?.len() == 64,
            "Неверный размер метки комплекта"
        );
        file.read_exact(&mut stamp)?;
        Ok(stamp)
    }

    pub(super) fn open(root: &Path) -> Result<Self> {
        let mut dirs = BTreeSet::new();
        let mut files = BTreeMap::new();
        let mut pins = vec![pin(root, true)?];
        let mut pending = vec![PathBuf::new()];
        while let Some(dir) = pending.pop() {
            for entry in fs::read_dir(root.join(&dir))? {
                ensure!(
                    dirs.len() + files.len() < 8192,
                    "Слишком много объектов в комплекте"
                );
                let entry = entry?;
                ensure!(
                    entry.file_name().to_str().is_some_and(valid_component),
                    "Недопустимое имя в кеше"
                );
                let path = dir.join(entry.file_name());
                let directory = entry.file_type()?.is_dir();
                let file = pin(&entry.path(), directory)?;
                if path == Path::new(STAMP) {
                    ensure!(!directory, "Ожидается файл с меткой комплекта");
                    pins.push(file);
                } else if directory {
                    pins.push(file);
                    dirs.insert(path.clone());
                    pending.push(path);
                } else {
                    files.insert(path, file);
                }
            }
        }
        Ok(Self {
            dirs,
            files,
            _pins: pins,
        })
    }

    // В отпечаток входят имена, типы и длины объектов, включая пустые каталоги.
    // Проверка без ZIP нужна только для предыдущей версии, которая не запускается.
    pub(super) fn check(
        &mut self,
        id: &[u8],
        mut source: Option<(&Layout, &mut Archive<'_>)>,
    ) -> Result<[u8; 64]> {
        if let Some((layout, _)) = &source {
            ensure!(
                self.dirs == layout.dirs && self.files.keys().eq(layout.files.keys()),
                "Изменен состав комплекта"
            );
        }
        let mut hash = Sha256::new();
        hash.update(b"ScreenBridge-v1");
        hash.update(id);
        for dir in &self.dirs {
            hash.update(dir.as_os_str().as_encoded_bytes());
            hash.update([0, b'd']);
        }
        let mut remaining = MAX_UNPACKED;
        let mut block = vec![0; 65536];
        let mut expected = vec![0; 65536];
        for (path, file) in &mut self.files {
            let size = file.metadata()?.len();
            remaining = remaining
                .checked_sub(size)
                .context("Слишком большой комплект")?;
            hash.update(path.as_os_str().as_encoded_bytes());
            hash.update([0, b'f']);
            hash.update(size.to_le_bytes());
            let mut entry = if let Some((layout, archive)) = &mut source {
                let entry = archive.by_index(layout.files[path])?;
                ensure!(entry.size() == size, "Изменен размер файла");
                Some(entry)
            } else {
                None
            };
            let mut compared = 0;
            loop {
                let n = file.read(&mut block)?;
                if n == 0 {
                    break;
                }
                compared += n as u64;
                ensure!(compared <= size, "Размер файла изменился");
                if let Some(entry) = &mut entry {
                    entry.read_exact(&mut expected[..n])?;
                    ensure!(
                        block[..n] == expected[..n],
                        "Содержимое файла не совпадает с ZIP"
                    );
                }
                hash.update(&block[..n]);
            }
            ensure!(compared == size, "Размер файла изменился");
            if let Some(mut entry) = entry {
                ensure!(
                    entry.read(&mut expected[..1])? == 0,
                    "Поврежден встроенный ZIP"
                );
            }
        }
        let mut stamp = [0; 64];
        stamp[..32].copy_from_slice(id);
        stamp[32..].copy_from_slice(&hash.finalize());
        Ok(stamp)
    }
}

pub(super) fn publish(cache: &Path, staging: &Path, current: &Path, replace: bool) -> Result<()> {
    let previous = if replace {
        // Ничего не удаляем рекурсивно, даже если операция будет прервана.
        let backup = tempfile::Builder::new()
            .prefix(".previous-")
            .tempdir_in(cache)?
            .keep()
            .join("current");
        fs::rename(current, &backup)
            .context("Не удалось перенести старый комплект. Закройте все окна ScreenBridge")?;
        Some(backup)
    } else {
        None
    };
    if let Err(error) = fs::rename(staging, current) {
        if let Some(backup) = previous {
            if fs::symlink_metadata(current).is_ok() || fs::rename(&backup, current).is_err() {
                bail!(
                    "Не удалось вернуть предыдущий комплект. Он сохранен в {}",
                    backup.display()
                );
            }
        }
        return Err(error).context("Не удалось сохранить новый комплект ScreenBridge");
    }
    Ok(())
}
