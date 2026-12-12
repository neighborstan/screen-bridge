# ScreenBridge

![Version](https://img.shields.io/badge/version-0.1.0-blue)
![License](https://img.shields.io/badge/license-MIT-green)
![Platform](https://img.shields.io/badge/platform-Windows%2010%2F11-0078D4)
![Rust](https://img.shields.io/badge/Rust-1.93%2B-b7410e)
![GStreamer](https://img.shields.io/badge/GStreamer-1.28.3-655CED)
![Protocol](https://img.shields.io/badge/protocol-RTSP%2FTCP-lightgrey)

ScreenBridge - Windows-приложение для просмотра экрана другого компьютера в
домашней LAN.

Стек: Rust + official GStreamer MSVC + H.264 + RTSP/TCP + Basic auth.

## Запуск без установки

Скопируйте один и тот же `ScreenBridge.exe` на оба ПК с Windows 10/11 x64.
Устанавливать Rust и GStreamer для запуска не нужно.

1. На компьютере, чей экран нужно показать, откройте приложение. В разделе
   Host выберите адрес домашней сети и нажмите "Показать мой экран".
2. На втором ПК откройте приложение. В разделе Viewer введите IPv4 и ключ
   из окна Host. Нажмите "Подключиться". Видео откроется в отдельном окне.
3. Чтобы прекратить показ, нажмите "Остановить" на Host или закройте его окно.
   При новом запуске показа создается новый ключ.

Используйте только доверенную сеть. Видео и учетные данные RTSP передаются
без шифрования. Если Windows запрашивает доступ для Host, проверьте программу
и профиль сети. Для соединения нужен входящий TCP на порт 8554 на стороне
Host. Для теста на одном ПК откройте две копии, выберите "Только этот ПК"
и подключитесь к `127.0.0.1`.

При первом запуске файлы распаковываются в
`%LOCALAPPDATA%\ScreenBridge\Portable\runtime`. При следующих запусках
приложение проверяет их и использует повторно. Журналы находятся в соседнем
каталоге `logs`. Portable не использует TOML установленной версии.

## Сборка из исходников

- Windows 10/11 x64.
- Rust stable `x86_64-pc-windows-msvc`.
- Official GStreamer Windows MSVC runtime + devel одной версии.
- Для portable нужны Windows SDK и распространяемые DLL Visual C++ x64
  из Visual Studio Build Tools.

### Проверка окружения

```powershell
.\scripts\check-gstreamer.ps1
```

Скрипт автоматически использует локальную установку GStreamer из
`.local\gstreamer\msvc_x86_64`, если она есть.

Exit code `0` - окружение готово. Exit code `1` - есть критическая проблема,
которую нужно исправить перед GStreamer smoke.

### Сборка portable

```powershell
.\scripts\build-portable.ps1
```

Результат - `dist\ScreenBridge.exe`. Если сборка не находит библиотеки
Visual C++, передайте `-VcRedistDir` с путем к каталогу x64
`Microsoft.VC143.CRT`. Проверка собранного файла в PowerShell 7
выполняется командой `.\scripts\test-portable.ps1`.

### Сборка дополнительного установщика

```powershell
.\scripts\build-installer.ps1
```

Скрипт проверяет prerequisites, при отсутствии Inno Setup 6 предложит
установить его через `winget`, соберет release binaries и упакует app-local
GStreamer runtime.

Готовый installer появится в `dist\`:

```text
dist\ScreenBridge-0.1.0-windows-x64-setup.exe
```

Если нужно только проверить prereqs без автоматической установки tools:

```powershell
.\scripts\build-installer.ps1 -NoInstallMissingTools
```

## Запуск установленной версии

Запустите installer из `dist\`:

```text
dist\ScreenBridge-0.1.0-windows-x64-setup.exe
```

Установленная версия создает конфиги в `%APPDATA%\ScreenBridge`:

- `host.toml` - настройки компьютера, чей экран нужно показать.
- `viewer.toml` - настройки компьютера, который смотрит экран.

Перед первым запуском откройте Start Menu shortcut `ScreenBridge Config` и
измените token, LAN subnet и адрес host в конфигах.

Основные Start Menu shortcuts:

- `ScreenBridge Host` - запускает host с `%APPDATA%\ScreenBridge\host.toml`.
- `ScreenBridge Viewer` - запускает viewer с `%APPDATA%\ScreenBridge\viewer.toml`.
- `ScreenBridge Allow Host Firewall` - создает или обновляет inbound firewall
  rule для host TCP port после UAC/Admin подтверждения.

## Host RTSP server

Создайте локальный config из примера:

```powershell
Copy-Item config\host.example.toml config\host.local.toml
```

Перед запуском измените:

- `security.access_token` - secret token не короче 16 символов, не placeholder.
- `security.allow_subnet` - разрешенная IPv4 subnet, например
  `"192.168.1.0/24"`. Значение `"any"` отключает subnet filtering и дает
  warning.
- `server.bind_ip` - можно оставить закомментированным для автоматического
  выбора LAN IPv4 или задать явно.

Запуск host:

```powershell
.\scripts\env-gstreamer.ps1
cargo run -p screen-bridge-host -- --config config\host.local.toml
```

Host печатает bind address, path, masked RTSP URL, Basic auth user и masked token.
RTSP Basic auth обязателен, `server.max_clients = 1` enforced, clients вне
`security.allow_subnet` отклоняются.

Проверка host diagnostics:

```powershell
cargo run -p screen-bridge-host -- --diagnose --config config\host.local.toml
```

Полный VLC URL с token выводится только явной командой:

```powershell
cargo run -p screen-bridge-host -- --print-vlc-url --config config\host.local.toml
```

В VLC на другом компьютере в LAN откройте этот URL и используйте RTSP/TCP
transport.

## Viewer

Создайте локальный config из примера:

```powershell
Copy-Item config\viewer.example.toml config\viewer.local.toml
```

Перед запуском измените:

- `connection.host` - LAN IP компьютера, где запущен host.
- `connection.access_token` - тот же token, что в host config.

Запуск viewer:

```powershell
.\scripts\env-gstreamer.ps1
cargo run -p screen-bridge-viewer -- --config config\viewer.local.toml
```

Viewer подключается по RTSP/TCP с Basic auth и открывает окно с видео host
screen.

Для проверки host и viewer на одной машине viewer может подключаться к
`127.0.0.1`. В этом случае host config должен разрешать loopback:
`security.allow_subnet = "127.0.0.1/32"` или временно
`security.allow_subnet = "any"`. Если оставить только LAN subnet, например
`"192.168.1.0/24"`, host отклонит loopback-клиент с `403 Forbidden`.

## Если viewer получает timeout

С viewer-компьютера проверьте TCP port host:

```powershell
Test-NetConnection -ComputerName <host-ip> -Port 8554
```

Если `TcpTestSucceeded` равен `False`, проверьте, что Host запущен, адрес
совпадает с текущим адресом Host и оба ПК находятся в одной домашней сети.
При выборе "Только этот ПК" подключения с других компьютеров невозможны.

Проверьте правила брандмауэра на стороне Host. Для portable путь к
`screen-bridge-host.exe` находится внутри каталога `runtime` и может меняться
при обновлении. Ограничивайте доступ программой Host, частным профилем,
домашней подсетью и TCP-портом Host. Ярлык установленной версии
`ScreenBridge Allow Host Firewall` разрешает порт для всех профилей и
программ. Для portable такое широкое разрешение не требуется.

Если host привязан к LAN IP, проверка `127.0.0.1:8554` на host может быть
`False`. Это нормально. Проверяйте именно IP из строки `Bind: <host-ip>:8554`.

## GStreamer smoke

Локальная проверка захвата экрана:

```powershell
.\scripts\smoke-local-capture.ps1
```

Откроется окно preview. Для остановки нажать `Ctrl+C`.
Если preview-окно попадает в область захвата, будет виден зеркальный повтор
одного и того же окна. Это нормальный признак того, что экран действительно
захватывается.

Проверка кодирования H.264 без окна:

```powershell
.\scripts\smoke-local-capture.ps1 -Encode
```

По умолчанию encode smoke работает 10 секунд. Длительность можно задать явно:

```powershell
.\scripts\smoke-local-capture.ps1 -Encode -DurationSeconds 15
```

Если DXGI-захват не работает в текущей сессии, можно попробовать WGC:

```powershell
.\scripts\smoke-local-capture.ps1 -CaptureApi wgc
```

RTSP smoke server без auth/security:

```powershell
.\scripts\smoke-rtsp-server.ps1
```

На втором компьютере в LAN открыть в VLC:

```text
rtsp://<host-ip>:8554/screen
```

В VLC нужно использовать RTSP/TCP transport. Скрипт останавливается через
`Ctrl+C`.

## Лицензия

Проект распространяется по лицензии MIT. См. `LICENSE`.
