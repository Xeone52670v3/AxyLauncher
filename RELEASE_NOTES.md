## AxyLauncher v0.5.4 — What's New

### Security
- **Zip Slip / Path Traversal Protection**: Added strict path validation (`safe_join_under`) across all modpack and archive extractors (`.mrpack`, FTB, Technic, Horizon `.zip`, worlds, and mod/asset updaters). Malicious archive entries with `..`, absolute paths, drive prefixes, or symlink escapes outside the instance directory are now safely rejected.

### New Features & Improvements
- **Dynamic Horizon (Rust) Version Catalog**: Removed hardcoded Horizon versions (`26.3`, `latest`). The launcher now paginates GitHub Releases, filters game builds, and reads each build's `sdk.json` (`build.game`) to group releases dynamically by Minecraft version (`26.4.1`, `26.3`, `0.2.x (Legacy)`, etc.) — future versions like `27.1` appear automatically. Also added cross-platform Horizon archive selection and extraction (Linux `.tar.gz`, Windows & macOS `.zip`).
- **Ely.by & Skin Patcher Overhaul**:
  - Selecting **Never** in *Use Ely.by skin system* now hides the entire patcher configuration section (preserving saved settings) and guarantees zero `-javaagent` or `-Dauthlibinjector.*` flags are passed to the JVM.
  - Replaced the redundant **Disabled** patcher backend with **Custom**, allowing you to choose your own patcher `.jar` file and pass optional custom `-javaagent` / JVM arguments.
  - Added automatic backward-compatible config migration: legacy configs with `Disabled` safely migrate to `Never` without parse errors.
- **Offline Minecraft Username Validation**: Added strict validation (`3–16` characters, ASCII `A-Z`, `a-z`, `0-9`, `_`) when adding an offline account, displaying a clear inline error in the modal instead of letting Minecraft fail on launch.
- **License Synced to MPL-2.0**: Updated all license metadata and documentation (`Cargo.toml`, `README.md`, `README.ru.md`, Linux packaging, and the About dialog) to `MPL-2.0` matching `LICENSE`.

---

## AxyLauncher v0.5.4 — Что нового

### Безопасность
- **Защита от Zip Slip / Path Traversal**: добавлена строгая проверка путей (`safe_join_under`) во всех распаковщиках модпаков и архивов (`.mrpack`, FTB, Technic, Horizon `.zip`, миры, автообновление модов и ассетов). Вредоносные пути с `..`, абсолютные пути, диски Windows и выход через симлинки за пределы папки сборки теперь блокируются.

### Новые возможности и улучшения
- **Динамический каталог версий Horizon (Rust)**: убран хардкод версий (`26.3`, `latest`). Лаунчер теперь листает страницы GitHub Releases, отфильтровывает игровые сборки и читает `sdk.json` (`build.game`) для автоматической группировки по версиям Minecraft (`26.4.1`, `26.3`, `0.2.x (Legacy)` и т.д.) — новые версии вроде `27.1` будут появляться сами. Также добавлена кроссплатформенная загрузка и распаковка архивов Horizon (Linux `.tar.gz`, Windows и macOS `.zip`).
- **Переработка вкладки «Ely.by & Skin Patcher»**:
  - При выборе **Никогда** в *Использовать систему скинов Ely.by* нижний блок настроек патчера полностью скрывается (с сохранением выбранных параметров), а при запуске игры не добавляются никакие `-javaagent` и `-Dauthlibinjector.*` флаги.
  - Режим патчера **Отключён** заменён на **Свой (Custom)** с выбором собственного `.jar` файла патчера и опциональным полем аргументов для `-javaagent` / JVM.
  - Добавлена безопасная миграция старых конфигов: устаревшее значение `Disabled` автоматически переводится в режим `Никогда` без ошибок чтения настроек.
- **Проверка никнейма для Offline-аккаунтов**: добавлена валидация по правилам Minecraft (`3–16` символов, только латиница, цифры и `_`) с показом понятной ошибки прямо в окне добавления аккаунта.
- **Актуализация лицензии MPL-2.0**: обновлены все упоминания лицензии в `Cargo.toml`, `README.md`, `README.ru.md`, пакетных метаданных Linux и окне «О программе» в соответствии с файлом `LICENSE`.
