## AxyLauncher v0.5.2 — What's New

### New Features & UI Improvements
- **Instance Statuses (Ready / Incomplete / Crashed)**: Instances now track and display their actual state on the right side of each card and in the Instance Actions Sidebar with color-coded indicators:
  - **Ready** (green) — instance is downloaded and ready to play.
  - **Incomplete** (amber) — download was interrupted or `.minecraft` files are missing.
  - **Crashed** (red) — the last game session exited with an error/crash (automatically resets back to **Ready** after a clean launch).
- **Dedicated Playtime Pill Next to Version**: Playtime (`0 min`, `25 min`, `2 h 15 min`, etc.) is now displayed separately on the left right next to the Minecraft version badge, styled to match the version pill with a subtle clock icon.

### Localization Fixes
- **Complete 9-Language Translation Audit**: Audited all UI strings across `ui/main.slint`, `src/*.rs`, and `src/crash_analyzer.rs` — added 28 missing translation keys across all 9 supported languages (Worlds & Servers tabs, crash diagnostics banner & quick-fix buttons, download statuses, and localized units `h`, `min`, `MB`, `KB`, `custom`, `Enabled`, `Disabled`, `Incomplete`, `Crashed`).

---

## AxyLauncher v0.5.2 — Что нового

### Новые возможности и улучшения интерфейса
- **Статусы сборок (Готов / Недокачано / Краш)**: сборки теперь отслеживают и отображают свой статус в правой колонке карточки и в боковой панели с цветовой индикацией:
  - **Готов** (зелёный) — сборка загружена и готова к запуску.
  - **Недокачано** (янтарный) — загрузка прервалась или отсутствуют файлы `.minecraft`.
  - **Краш** (красный) — последний запуск завершился с ошибкой/крашем (автоматически сбрасывается на **Готов** после успешного запуска).
- **Отдельное время игры возле версии**: время игры (`0 мин`, `25 мин`, `2 ч 15 мин` и т.д.) теперь отображается отдельной пилюлей с иконкой часов слева рядом с бейджем версии и оформлено в том же стиле.

### Исправления локализации
- **Полный аудит переводов на 9 языков**: проверены все строки интерфейса в `ui/main.slint`, `src/*.rs` и `src/crash_analyzer.rs` — добавлено 28 недостающих ключей перевода на все 9 языков (вкладки Миры и Серверы, диагностика крашей и кнопки быстрого исправления, статусы загрузки, а также локализация единиц измерения `ч`, `мин`, `МБ`, `КБ`, `своя`, `Включен`, `Выключен`, `Недокачано`, `Краш`).
