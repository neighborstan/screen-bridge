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
   Если доступно несколько сетей, при следующем запуске приложение предложит
   прежнюю сеть после проверки ее идентификатора, адреса и маски.
   Если Windows считает сеть общедоступной, проверьте профиль в параметрах
   Windows. Выбирайте частный профиль только для доверенной сети.
2. Когда Host начнет принимать подключения, нажмите "Скопировать IP и ключ".
   Отправьте строку в личном сообщении только тому, кому показываете экран.
3. На втором ПК скопируйте сообщение целиком. В разделе Viewer нажмите
   "Вставить IP и ключ", проверьте адрес и нажмите "Подключиться".
   Можно ввести IP и ключ вручную. Регистр букв и дефисы в ключе не важны.
   Видео откроется в отдельном окне.
4. Чтобы прекратить показ, нажмите "Остановить" на Host или закройте его окно.
   При новом запуске показа создается новый ключ.

Кнопка копирования просит Windows исключить строку из истории буфера обмена
и облачной синхронизации. Текст остается доступен для обычной вставки, пока
вы не скопируете что-то другое. Пересланное сообщение содержит действующий
ключ до остановки Host.

Видео и учетные данные RTSP передаются без шифрования. Для теста на одном
ПК откройте две копии, выберите "Только этот ПК" и подключитесь к
`127.0.0.1`. При этом разрешение на входящие подключения из сети не требуется.

Перед обновлением закройте все окна ScreenBridge. Рабочие файлы проверяются
при запуске и распаковываются в `%LOCALAPPDATA%\ScreenBridge\Portable\runtime\current`.
Журналы находятся в `%LOCALAPPDATA%\ScreenBridge\Portable\logs`.
Portable не использует TOML установленной версии.

## Разрешение для домашней сети

При отсутствии подходящего правила проверьте в окне Host программу, адрес,
порт и подсеть Viewer. После вашего согласия Windows запросит подтверждение
для системной утилиты `netsh.exe`. Правило разрешает входящий TCP для
конкретного Host на выбранном IPv4 и порту только в частном профиле и только
из указанной подсети. Для portable используется порт 8554.

Правило остается после остановки. Его можно проверить или удалить в
брандмауэре Windows в списке входящих правил с именем `ScreenBridge Host TCP`
и номером порта. Изменение адреса или подсети может потребовать нового
подтверждения. Прежние правила приложение не изменяет.

При смене сети или потере подтверждения частного профиля показ из окна
portable или ярлыка Host останавливается. Проверьте сеть и запустите показ заново.

## Проверка подключения

1. На ПК с экраном выберите сеть и нажмите "Проверить Host". Можно
   проверять и во время показа. Адрес `127.0.0.1` работает только на этом ПК.
   Если порт занят другой программой, проверьте, не запущена ли вторая копия.
2. Для домашней сети проверьте профиль выбранного адаптера. Если Windows
   считает сеть общедоступной, из отчета можно открыть параметры сети.
   Выбирайте частный профиль только для доверенной сети.
3. Запустите показ. На другом ПК введите адрес Host и нажмите "Проверить
   подключение". Вводить ключ для проверки не нужно. Успешная проверка TCP
   означает только ответ порта. Для просмотра введите ключ и подключитесь.

При таймауте сверьте адрес Host и подключение обоих ПК к одной сети.
Проверьте входящие правила брандмауэра на стороне Host. Для домашней сети
сверьте адрес, программу `screen-bridge-host.exe`, порт TCP, профиль и подсеть
с данными проверки Host. Сама проверка не меняет правила Windows.

## Сборка из исходников

- Windows 10/11 x64.
- Rust stable `x86_64-pc-windows-msvc`.
- Official GStreamer Windows MSVC runtime + devel одной версии.
- Для сборки обеих поставок нужны Windows SDK и распространяемые DLL
  Visual C++ x64 из Visual Studio Build Tools. Если автоматический поиск
  не сработал, передайте скрипту `-VcRedistDir` с путем к каталогу x64
  `Microsoft.VC143.CRT`.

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

Результат - `dist\ScreenBridge.exe`. Проверка собранного файла в PowerShell 7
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

Перед первым запуском откройте `ScreenBridge Config`, замените ключ из
примера на одинаковый новый ключ в обоих файлах и укажите адрес Host в
`viewer.toml`. На ПК с экраном откройте "ScreenBridge - Проверить подключение",
выберите сеть и нажмите "Настроить Host для домашней сети". Сверьте изменения
адреса и подсети. Перед записью приложение сохраняет копию `host.toml`.
Если права на файл или его папку допускают доступ других пользователей,
автоматическое изменение отменяется. Можно использовать portable.

Основные Start Menu shortcuts:

- `ScreenBridge Host` - запускает host с `%APPDATA%\ScreenBridge\host.toml`.
- `ScreenBridge Viewer` - запускает viewer с `%APPDATA%\ScreenBridge\viewer.toml`.
- `ScreenBridge - Проверить подключение` - проверяет выбранную роль по тому же
  файлу настроек без запуска показа.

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
- `server.bind_ip` - IPv4 домашней сети. Если подходящий адрес один,
  Host выберет его автоматически. При нескольких адресах укажите нужный явно.

Запуск host:

```powershell
.\scripts\env-gstreamer.ps1
cargo run -p screen-bridge-host -- --config config\host.local.toml
```

Host печатает bind address, path, masked RTSP URL, Basic auth user и masked token.
RTSP Basic auth обязателен, `server.max_clients = 1` enforced, clients вне
`security.allow_subnet` отклоняются.

Для диагностики укажите файл настроек нужной роли.

```powershell
cargo run -p screen-bridge-host -- --diagnose --config config\host.local.toml
cargo run -p screen-bridge-viewer -- --diagnose --config config\viewer.local.toml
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

Для локальной проверки через TOML задайте Host `server.bind_ip = "127.0.0.1"`
и `security.allow_subnet = "127.0.0.1/32"`. В Viewer укажите
`connection.host = "127.0.0.1"`.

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

Для локальной проверки RTSP без авторизации запустите скрипт.

```powershell
.\scripts\smoke-rtsp-server.ps1
```

На том же компьютере откройте поток в VLC.

```text
rtsp://127.0.0.1:8554/screen
```

В VLC нужно использовать RTSP/TCP transport. Скрипт останавливается через
`Ctrl+C`.

## Лицензия

Проект распространяется по лицензии MIT. См. `LICENSE`.
