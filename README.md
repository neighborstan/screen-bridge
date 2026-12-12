<h1 align="center"><img src="installer/assets/screenbridge.svg" width="36" height="36" align="top" alt=""> ScreenBridge</h1>

<p align="center">
  <a href="CHANGELOG.md"><img src="https://img.shields.io/badge/version-0.2.0-blue" alt="Версия 0.2.0"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-green" alt="Лицензия MIT"></a>
  <img src="https://img.shields.io/badge/platform-Windows%2010%2F11%20x64-0078D4" alt="Windows 10/11 x64">
  <a href="#сборка"><img src="https://img.shields.io/badge/Rust-1.93%2B-b7410e?logo=rust&amp;logoColor=white" alt="Rust 1.93+"></a>
  <img src="https://img.shields.io/badge/GStreamer-1.28.3-655CED" alt="GStreamer 1.28.3">
  <img src="https://img.shields.io/badge/protocol-RTSP%2FTCP-lightgrey" alt="RTSP/TCP">
</p>

<p align="center">
  Покажите экран одного компьютера на другом в домашней сети.<br>
  <strong>Один EXE для обоих ПК · Без установки</strong>
</p>

<p align="center">
  <a href="#быстрый-старт">Быстрый старт</a> ·
  <a href="#помощь">Помощь</a> ·
  <a href="#сборка">Сборка</a> ·
  <a href="#код-проекта">Код проекта</a>
</p>

## Быстрый старт

Запустите один и тот же **`ScreenBridge.exe`** на обоих ПК в одной домашней сети.
Если у вас исходники, [соберите приложение](#сборка) один раз и скопируйте `dist\ScreenBridge.exe` на второй ПК.

1. На компьютере, чей экран хотите показать, выберите сеть в разделе **Host** слева.
   Нажмите **Показать мой экран**. Если Windows запросит разрешение, проверьте параметры доступа.
2. Нажмите **Скопировать IP и ключ**. Отправьте строку в личном сообщении на второй ПК.
3. На втором ПК скопируйте сообщение целиком. В разделе **Viewer** справа нажмите **Вставить IP и ключ**,
   сверьте адрес и нажмите **Подключиться**. Видео откроется в отдельном окне.

<p align="center">
  <a href="assets/readme/host-window.png"><img src="assets/readme/host-panel.png" width="44%" alt="Host после запуска показа. Открыть полное окно Host."></a>
  <a href="assets/readme/viewer-window.png"><img src="assets/readme/viewer-panel.png" width="44%" alt="Viewer после вставки IP и ключа. Открыть полное окно Viewer."></a>
  <br><sub>Нажмите на снимок, чтобы открыть окно целиком. IP и ключ приведены для примера.</sub>
</p>

Нажмите **Остановить** на Host или закройте его окно, чтобы завершить показ.
При новом запуске Host создаст другой ключ.

> **Только для доверенной сети.** Видео и ключ передаются без шифрования.
> Отправляйте приглашение только тому, кому показываете экран.

## Помощь

<details>
<summary><strong>Windows запрашивает разрешение или показывает профиль Public</strong></summary>

- На Host нажмите **Проверить Host**. Если сеть отмечена как общедоступная,
  из отчета можно открыть параметры Windows. Выбирайте частный профиль
  только для своей доверенной сети.
- Если правила нет, перед показом приложение предложит разрешить входящий
  TCP для `screen-bridge-host.exe`. Сверьте программу, адрес, порт и подсеть
  Viewer. Для portable используется порт `8554`. После вашего согласия
  Windows запросит подтверждение для системной утилиты `netsh.exe`.
- Правило действует в частном профиле и сохраняется после показа.
  В брандмауэре Windows его можно найти по имени `ScreenBridge Host TCP`
  и номеру порта. При смене сети показ останавливается.

</details>

<details>
<summary><strong>Viewer не подключается</strong></summary>

1. На Host выберите адрес домашней сети и нажмите **Проверить Host**.
   Адрес `127.0.0.1` доступен только на этом ПК. Если порт занят, проверьте,
   не запущена ли вторая копия Host.
2. Начните показ. На Viewer введите IP и нажмите **Проверить подключение**.
   Ключ для этой проверки не нужен. Если порт не отвечает, сверьте сеть
   обоих ПК, адрес Host и правила брандмауэра на Host.
3. Если порт отвечает, заново скопируйте приглашение с текущим ключом.
   Можно ввести IP и ключ вручную. Регистр букв и дефисы в ключе не важны.

Для проверки на одном компьютере откройте две копии приложения.
В первой выберите **Только этот ПК** и запустите показ, во второй вставьте
приглашение и подключитесь. Разрешение для домашней сети не потребуется.

</details>

<details>
<summary><strong>Журналы, настройки и обновление portable</strong></summary>

| Что искать | Папка в Проводнике |
| --- | --- |
| Журналы portable | `%LOCALAPPDATA%\ScreenBridge\Portable\logs` |
| Библиотеки portable | `%LOCALAPPDATA%\ScreenBridge\Portable\runtime\current` |
| Настройки установленной версии | `%APPDATA%\ScreenBridge` |
| Журналы установленной версии | `%APPDATA%\ScreenBridge\logs` |

Закройте все окна ScreenBridge и замените `ScreenBridge.exe` на обоих ПК.
При запуске программа проверит и распакует нужные файлы.
Чтобы сверить версии на двух ПК, откройте свойства `ScreenBridge.exe`
в Проводнике и найдите "Версия продукта" на вкладке "Подробно".

</details>

<details>
<summary><strong>Как пользоваться версией с установщиком и ярлыками</strong></summary>

Установите `ScreenBridge-<версия>-windows-x64-setup.exe` на оба ПК.
Откройте **ScreenBridge Config** из меню "Пуск" на каждом компьютере.

1. На Host в `host.toml` задайте новый случайный `security.access_token`
   длиной от 16 символов. Сверьте `security.allow_subnet` с подсетью Viewer.
2. Откройте **ScreenBridge - Проверить подключение**, выберите сеть и нажмите
   **Настроить Host для домашней сети**. Перед сохранением изменений
   программа создаст резервную копию `host.toml`.
3. На Viewer в `viewer.toml` укажите IP компьютера с экраном в `connection.host`
   и тот же ключ в `connection.access_token`.
4. Запустите **ScreenBridge Host** на первом ПК и **ScreenBridge Viewer** на втором.

</details>

## Сборка

Команды выполняйте в **PowerShell 7** из корня репозитория.
Инструменты разработки нужны только на компьютере для сборки.

<details>
<summary><strong>Собрать и проверить ScreenBridge.exe</strong></summary>

- Rust stable 1.93 или новее с целью `x86_64-pc-windows-msvc`.
- Visual Studio Build Tools с C++, Windows SDK и библиотеками Visual C++ x64.
- GStreamer MSVC x64, пакеты Runtime и Development одной версии.
  Скрипты находят локальную копию в `.local\gstreamer\msvc_x86_64`.

```powershell
.\scripts\check-gstreamer.ps1
.\scripts\build-portable.ps1
.\scripts\test-portable.ps1
```

Готовый файл **`dist\ScreenBridge.exe`** содержит обе роли и библиотеки.
Если скрипт не находит библиотеки Visual C++, передайте ему
`-VcRedistDir` с путем к каталогу x64 `Microsoft.VC143.CRT`.

</details>

<details>
<summary><strong>Собрать установщик</strong></summary>

К инструментам для portable добавьте Inno Setup 6.
Если его нет, скрипт предложит установку через `winget`.

```powershell
.\scripts\build-installer.ps1
```

Готовый установщик находится в `dist\ScreenBridge-<версия>-windows-x64-setup.exe`.

</details>

<details>
<summary><strong>Проверка кода и запуск из исходников</strong></summary>

```powershell
.\scripts\env-gstreamer.ps1
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo test --locked --workspace
```

Для ручного запуска скопируйте [пример Host](config/host.example.toml)
и [пример Viewer](config/viewer.example.toml) в `config\host.local.toml`
и `config\viewer.local.toml`. Задайте одинаковый новый ключ в обоих файлах.
Для локальной проверки укажите `server.bind_ip = "127.0.0.1"`,
`security.allow_subnet = "127.0.0.1/32"` и `connection.host = "127.0.0.1"`.

В двух окнах PowerShell выполните `.\scripts\env-gstreamer.ps1`,
затем запустите по одной роли в каждом окне.

```powershell
cargo run -p screen-bridge-host -- --config config\host.local.toml
cargo run -p screen-bridge-viewer -- --config config\viewer.local.toml
```

Добавьте `--diagnose` перед `--config`, чтобы проверить настройки без показа.

</details>

## Код проекта

Host захватывает экран и кодирует видео в H.264. Viewer получает поток по RTSP
через TCP. За захват, кодирование и воспроизведение отвечает GStreamer.

| Где смотреть | Что там находится |
| --- | --- |
| [screen-bridge-portable](https://github.com/neighborstan/screen-bridge/tree/main/crates/screen-bridge-portable/src) | Окно, приглашения, запуск ролей и распаковка EXE |
| [screen-bridge-host](https://github.com/neighborstan/screen-bridge/tree/main/crates/screen-bridge-host/src) | Захват экрана, кодирование, RTSP-сервер и доступ к сеансу |
| [screen-bridge-viewer](https://github.com/neighborstan/screen-bridge/tree/main/crates/screen-bridge-viewer/src) | Подключение к Host и окно видео |
| [screen-bridge-core](https://github.com/neighborstan/screen-bridge/tree/main/crates/screen-bridge-core/src) | Общие настройки, диагностика сети и журналы |
| [scripts](https://github.com/neighborstan/screen-bridge/tree/main/scripts) · [installer](https://github.com/neighborstan/screen-bridge/tree/main/installer) | Проверки, сборка и установщик Windows |

[История изменений](CHANGELOG.md) · [Лицензия MIT](LICENSE)
