## AxyLauncher v0.5.0 — What's New

### New Features
- **Interactive 3D Skin Viewer**: Pure-Rust 3D Minecraft skin renderer (Classic & Slim models, outer armor/hat/sleeve layers, directional lighting, ground shadow) with smooth 360° mouse drag rotation and double-click camera reset.
- **"What's New" Post-Update Modal**: Automatically opens once on the first launch after updating, letting you scroll through the full release history all the way back to `v0.1.0` in your selected UI language (can be disabled in **Settings → Launcher** or via **Don't show again**).
- **GitHub Releases in News → Launcher**: The **News → Launcher** tab automatically fetches and displays all AxyLauncher releases from GitHub with localized EN/RU changelogs.
- **Automatic Linux Package-Manager Updates**: Auto-detects distro family via `/etc/os-release` (`pacman` for Arch/CachyOS/EndeavourOS/Manjaro, `apt`/`dpkg` for Debian/Ubuntu/Mint/Pop!_OS, `dnf`/`rpm` for Fedora/Nobara/RHEL, `zypper` for openSUSE), downloads the matching architecture package (`.pacman`, `.deb`, `.rpm`), installs via graphical `pkexec` (with terminal `sudo` fallback), and relaunches automatically.
- **Background Token Refresh & Expired Session Indicators**: Automatically refreshes all online account tokens (Microsoft, Ely.by, LittleSkin, Custom Yggdrasil) in the background on startup and displays a clear **Token expired** badge in both the top header pill and the Accounts menu when re-authentication is needed.
- **Sun ↔ Moon Morph Animation**: Smooth geometric morphing animation on the theme toggle button.

### Improvements & Fixes
- **Titlebar Polish**: Enlarged window caption buttons (`minimize` / `maximize` / `close`), aligned titlebar edges cleanly with the toolbar and panels, and refined app icon & title proportions.
- **Accounts List Layout**: Long account UUIDs now elide cleanly before shrinking action buttons (`Skins & Capes`, `Refresh`, `Select`, `Delete`).
- **Imported Instances Cleanup**: Imported/migrated instances now behave and display identically to regular instances (no hardcoded `"Импорт"` group or `"Мигрировано"` status).
- **Self-Updater Architecture Matching & macOS Signing**: Asset matching now selects the exact CPU architecture (`x86_64`/`amd64` vs `aarch64`/`arm64`), macOS DMG self-updates use `ditto` to preserve Apple Silicon code signatures, and CI builds both macOS ARM64 & Intel x86_64 in a single job.
- **Duplicate Vanilla Label Fix**: Fixed `Vanilla Vanilla` appearing in the instance details panel.

---

## AxyLauncher v0.5.0 — Что нового

### Новые возможности
- **Интерактивный 3D-просмотрщик скинов**: нативный 3D-рендерер скинов Minecraft на чистом Rust (модели Classic и Slim, второй слой шляпы/одежды, направленное освещение, мягкая тень) с вращением на 360° мышкой и сбросом камеры по двойному клику.
- **Окно «Что нового» после обновления**: автоматически открывается при первом запуске после обновления лаунчера и позволяет пролистать историю изменений всех версий вплоть до `v0.1.0` на выбранном языке интерфейса (можно отключить в **Настройки → Лаунчер** или кнопкой **«Больше не показывать»**).
- **Релизы с GitHub во вкладке «Новости → Лаунчер»**: вкладка новостей лаунчера автоматически подтягивает все релизы AxyLauncher с GitHub на нужном языке (RU/EN).
- **Автообновление через пакетный менеджер Linux**: автоматическое определение семейства дистрибутива через `/etc/os-release` (`pacman` для Arch/CachyOS/EndeavourOS/Manjaro, `apt`/`dpkg` для Debian/Ubuntu/Mint/Pop!_OS, `dnf`/`rpm` для Fedora/Nobara/RHEL, `zypper` для openSUSE), загрузка пакета нужной архитектуры (`.pacman`, `.deb`, `.rpm`), установка через графический `pkexec` (с fallback на терминал + `sudo`) и автоматический перезапуск.
- **Фоновое обновление токенов и индикатор истечения сессии**: при каждом запуске лаунчер в фоне обновляет токены всех онлайн-аккаунтов (Microsoft, Ely.by, LittleSkin, Custom Yggdrasil) и показывает заметный бейдж **«Токен устарел»** в верхней шапке и в меню аккаунтов, если требуется повторный вход.
- **Морфинг-анимация Солнце ↔ Луна**: плавное превращение иконки на кнопке переключения темы.

### Улучшения и исправления
- **Доработка заголовка окна**: увеличены кнопки управления окном (свернуть / развернуть / закрыть), выровнены отступы заголовка и кнопок по краям панелей, улучшены пропорции иконки и текста `AxyLauncher`.
- **Вёрстка списка аккаунтов**: длинная строка с UUID теперь аккуратно обрезается многоточием, не сжимая кнопки действий (`Скины и плащи`, `Обновить`, `Выбрать`, `Удалить`).
- **Очистка импортированных сборок**: импортированные/мигрированные сборки больше не получают группу `"Импорт"` и статус `"Мигрировано"` — они выглядят и работают как обычные сборки (уже существующие автоматически очищаются при запуске).
- **Учёт архитектуры в автообновлении и подпись macOS**: подбор файлов релиза теперь учитывает архитектуру процессора (`x86_64`/`amd64` vs `aarch64`/`arm64`), самообновление на macOS использует `ditto` для сохранения подписи Apple Silicon, а CI собирает обе macOS-версии в одной джобе.
- **Исправление дубля `Vanilla Vanilla`** в боковой панели информации о сборке.
