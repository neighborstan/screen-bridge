# Changelog

Все заметные изменения проекта фиксируются в этом файле.

Формат основан на Keep a Changelog, версии следуют SemVer.

## [Unreleased]

## [0.2.0] - 2026-12-12

### Added

- Номер версии в свойствах `ScreenBridge.exe` и установщика Windows.
- Кнопки копирования IP и ключа сеанса на Host и вставки обоих значений
  в Viewer в portable-версии.
- Один переносимый `ScreenBridge.exe` с выбором Host или Viewer, разовым
  ключом, локальным кэшем GStreamer и остановкой из окна.
- Сборка и автоматическая проверка portable на Windows x64.
- Проверка Host и Viewer в окне portable, из меню Пуск и через `--diagnose`.
  Отчет различает локальный режим, занятый порт, профиль сети и ошибки TCP.
- Разрешение входящего TCP для Host с подтверждением владельца, проверкой
  частной сети и повторной проверкой правил Windows.
- Настройка адреса и подсети установленного Host с резервной копией.

### Changed

- При нескольких активных адресах Host требует явного выбора сети.
- Установщик заменяет прежний ярлык открытия порта диагностикой без повышения
  прав. Существующие правила Windows не изменяются.
- В обе поставки входят проверенные библиотеки Visual C++ x64.
- Portable сохраняет путь к Host при обновлениях. Смена версии требует
  закрыть окна, которые используют предыдущую сборку.
- При смене сети или потере подтверждения частного профиля показ из portable
  и ярлыка Host останавливается.

### Fixed

- Ошибки разбора TOML и отладочный вывод скрывают ключ доступа.
- Закрытие окна видео D3D11 завершает просмотр без запуска резервного окна.
- Viewer передает учетные данные через свойства GStreamer. Диагностика
  не подставляет настройки по умолчанию при ошибке чтения файла.
- Тестовый RTSP-сервер без авторизации доступен только на этом компьютере.

## [0.1.0] - 2026-06-13

### Added

- Первый Windows installer `ScreenBridge-0.1.0-windows-x64-setup.exe`.
- Host-приложение `screen-bridge-host.exe` для публикации экрана по RTSP/TCP.
- Viewer-приложение `screen-bridge-viewer.exe` для просмотра RTSP/TCP stream.
- H.264 video pipeline на official GStreamer MSVC runtime.
- Basic auth, ограничение одного viewer и IPv4 subnet allowlist.
- App-local GStreamer runtime в installer, чтобы установленная версия не
  требовала системный GStreamer `PATH`.
- Конфиги `host.toml` и `viewer.toml` в `%APPDATA%\ScreenBridge`.
- Start Menu shortcuts для Host, Viewer, Config и разрешения Windows Firewall.
- Host diagnostics и viewer TCP preflight для более понятной диагностики
  сетевых ошибок.

### Fixed

- Viewer timeout до RTSP authentication теперь объясняется как недоступный TCP
  port с подсказкой про Windows Firewall и `Test-NetConnection`.
- Повторная установка очищает app-local runtime files перед копированием новой
  версии, не трогая пользовательские конфиги.
