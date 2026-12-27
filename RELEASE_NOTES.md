## AxyLauncher v0.5.5 — What's New

### New Features & Improvements
- **Full Prism Launcher Asset Management (Mods, Resource Packs, Shader Packs, Data Packs)**:
  - **Instant Search, Status Filter & Sorting**: Filter installed items by name, filename, author, version, description, or loader tag; filter by All / Enabled / Disabled; sort by Name (A–Z / Z–A), Size, Date modified, or Enabled first.
  - **Multi-Select & Bulk Actions**: Select individual or all items to bulk Enable, Disable, or Delete in one click.
  - **Rich Archive Metadata**: Automatically parses `fabric.mod.json`, `quilt.mod.json`, `META-INF/neoforge.mods.toml`, `META-INF/mods.toml`, `mcmod.info`, and `pack.mcmeta` (stripping Minecraft `§` codes) to display real names, version badges, loader/type tags, authors, descriptions, sizes, and modification dates — including unzipped pack folders.
  - **Prism-Style Details Panel**: Click any item to expand an animated bottom metadata card with full description, filename, author, version, date, and quick actions.
  - **Change Version / Rollback & Open Page**: Identify installed files via Modrinth SHA-1 or CurseForge MurmurHash2 fingerprint to switch/downgrade versions (highlighting the installed version and preserving `.disabled` state) or open the project page in your browser.
  - **Update Review Modal**: Check for updates across Modrinth and CurseForge with a review dialog showing `current → new` versions, checkboxes, and selective updating.
  - **Add Local Files, Export List & Configs Shortcut**: Multi-file native picker for `.jar` / `.zip` files, one-click Markdown list export to clipboard, and quick access to `.minecraft/config`.
- **Material 3 Expressive Animations**: Added sliding pill indicators for status filters, smooth cross-fade transitions between installed lists and downloaders, animated details drawer expansion, hover/checkbox transitions, and modal fade/slide animations (respecting `M3.animations-enabled`).
- **Non-Standard Offline Nickname Option**: Added an optional toggle for non-standard offline usernames with a bundled singleplayer bypass agent.
- **Full 8-Language Localization**: Translated all new Prism asset management labels, sort options, dialogs, and modals across all supported languages.

### Bug Fixes
- **Downloader Card Alignment**: Fixed card text blocks drifting to the right on short descriptions across all download pages (Mods, Resource Packs, Shader Packs, Data Packs, Worlds, Modpacks, and Version Picker).
- **Filter Preservation**: Toggling or deleting an individual mod/pack now preserves the active search filter, status filter, sort mode, and details panel.

---

## AxyLauncher v0.5.5 — Что нового

### Новые возможности и улучшения
- **Полный функционал Prism Launcher для Модов, Ресурспаков, Шейдерпаков и Датапаков**:
  - **Мгновенный поиск, фильтр статуса и сортировка**: фильтрация по названию, имени файла, автору, версии, описанию и тегу загрузчика; фильтр `Все / Вкл / Выкл`; сортировка по имени (А–Я / Я–А), размеру, дате изменения и статусу включения.
  - **Множественный выбор и массовые действия**: чекбоксы на каждой строке, `Выбрать все`, массовое включение, отключение и удаление.
  - **Метаданные из архивов и папок**: автоматический разбор `fabric.mod.json`, `quilt.mod.json`, `META-INF/neoforge.mods.toml`, `META-INF/mods.toml`, `mcmod.info` и `pack.mcmeta` (с очисткой `§`-кодов) — реальные названия, бейджи версий и загрузчиков, авторы, описания, размеры, даты изменения и поддержка распакованных папок.
  - **Нижняя панель подробностей (как в Prism)**: при клике по элементу плавно раскрывается карточка с описанием, именем файла, автором, версией, датой и быстрыми кнопками.
  - **Смена версии / откат и открытие страницы**: определение установленного файла на Modrinth (SHA-1) и CurseForge (MurmurHash2) для смены/отката версии (с отметкой `Установлена` и сохранением `.disabled`) и открытия страницы проекта.
  - **Окно проверки обновлений**: обзор всех доступных обновлений (`текущая → новая` версия) с чекбоксами и выборочным обновлением.
  - **Добавление локальных файлов, экспорт списка и кнопка «Конфиги»**: мультивыбор `.jar` / `.zip`, копирование Markdown-списка в буфер обмена и быстрый доступ к папке `config`.
- **Выразительные M3-анимации**: скользящая пилюля фильтра статуса, кросс-фейд между списком и скачивалкой, плавное выезжание панели подробностей, анимации hover/чекбоксов и модальных окон (с учётом настройки анимаций).
- **Нестандартные оффлайн-ники**: добавлена опция нестандартных никнеймов со встроенным байпас-агентом для одиночной игры.
- **Переводы на 8 языков**: переведены все новые элементы интерфейса, сортировки, диалоги и модальные окна.

### Исправления
- **Выравнивание карточек скачивания**: исправлено съезжание текста карточек вправо на всех страницах скачивания (Моды, Ресурспаки, Шейдеры, Датапаки, Миры, Модпаки и окно выбора версий).
- **Сохранение фильтров**: переключение или удаление отдельного элемента больше не сбрасывает текущий фильтр, сортировку и панель подробностей.
