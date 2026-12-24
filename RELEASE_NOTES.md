## AxyLauncher v0.5.3 — What's New

### Fixes
- **Windows Portable & MSI Auto-Updater Fix**: Completely rewrote the Windows self-updater helper using UTF-8 BOM PowerShell (`Wait-Process` + `Move-Item`/`Copy-Item` + `Start-Process` with `CREATE_NO_WINDOW`) and same-folder staging for portable `.exe` builds. Fixes silent update failures caused by `cmd.exe`'s broken `timeout` in detached mode, garbled Cyrillic/Unicode user paths (CP866 vs UTF-8), cross-drive moves (`C:\Temp` → `D:\`), and mutually exclusive `CREATE_NO_WINDOW | DETACHED_PROCESS` creation flags.

### New Features & UI Improvements
- **Refresh & Update Buttons Everywhere**: Added dedicated **Refresh** (rescan folder on disk + fetch missing icons) and **Update** (check & download newer versions) buttons across **Mods, Resource Packs, Shader Packs, and Data Packs** tabs.
- **CurseForge & Modrinth Asset Icons**: Added batch CurseForge `MurmurHash2` fingerprint icon lookup (`/v1/fingerprints/432` + `/v1/mods`) alongside embedded archive icons and Modrinth SHA-1 icon fetching, cached locally on disk.
- **Refined Drag Cursor Behavior**: Instance and account cards now show a normal `pointer` on hover, open hand (`grab`) over the `⋮⋮` drag handle dots, and closed hand (`grabbing`) while holding to drag.

---

## AxyLauncher v0.5.3 — Что нового

### Исправления
- **Исправление автообновления на Windows (портативный `.exe` и `.msi`)**: полностью переписан Windows-помощник автообновления на PowerShell с UTF-8 BOM (`Wait-Process` + `Move-Item`/`Copy-Item` + `Start-Process` с флагом `CREATE_NO_WINDOW`) и скачиванием нового `.exe` прямо рядом с текущим файлом. Исправлены сбои обновления из-за неработающего `timeout` в detached `cmd.exe`, кириллических/Unicode-путей пользователя (конфликт CP866 и UTF-8), переноса между дисками (`C:\Temp` → `D:\`) и конфликтующих флагов `CREATE_NO_WINDOW | DETACHED_PROCESS`.

### Новые возможности и улучшения интерфейса
- **Кнопки Refresh («Обновить») и Update («Обновить версии») везде**: добавлены во все 4 вкладки — **Моды, Ресурспаки, Шейдеры и Датапаки** (отдельно пересканирование папки + догрузка иконок и отдельно обновление версий).
- **Иконки ассетов с CurseForge и Modrinth**: добавлена фоновая батч-подгрузка иконок с CurseForge по отпечаткам `MurmurHash2` (`/v1/fingerprints/432` + `/v1/mods`) в дополнение к встроенным иконкам из `.jar`/`.zip` и иконкам с Modrinth.
- **Точный курсор руки при перетаскивании**: на карточках сборок и аккаунтов теперь обычный курсор (`pointer`), при наведении на точки `⋮⋮` — открытая рука (`grab`), а при зажатии мыши — зажатая рука (`grabbing`).
