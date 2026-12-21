## AxyLauncher v0.5.1 — What's New

### New Features
- **Smooth 1:1 Drag-to-Reorder & Move Up/Down Controls**: Drag instances and accounts smoothly across any number of slots in either direction with `grab`/`grabbing` hand cursors, clean selection fade-out while dragging, and subtle **Move Up / Move Down** actions in both the Instance and Account sidebars.
- **Redesigned Accounts Tab**: Cleaner account cards with Minecraft skin head avatars (Microsoft, Ely.by, LittleSkin, Custom Yggdrasil, and Offline), a collapsible right-hand Account Actions Sidebar (1st click opens actions, 2nd click or double-click selects as active game account), and a dedicated **Add Account** modal dialog.
- **Universal Skin Manager + Offline Singleplayer Skins + 3D/2D Toggle**:
  - **Change Skin** button is now available for **all** account types.
  - **Offline accounts** get full skin management (gallery, URL/player/file import, Classic/Slim model, reset) that automatically applies the chosen skin in Minecraft singleplayer via a lightweight local resource pack (`AxyLauncher_OfflineSkin.zip`).
  - **Ely.by / LittleSkin / Custom Yggdrasil** accounts display their live 3D/2D skin preview with a 1-click **Open Skins Website** button and **Refresh Preview**.
  - Added a **`3D | 2D`** view mode toggle inside the Skin Viewer.
- **Unified Resource Packs, Shaders & Data Packs Tabs + Asset Icons**:
  - Resource Packs, Shader Packs, and Data Packs now match the Mods tab: folders and file extensions (`.zip`, `.jar`, `.disabled`) are hidden, and each tab includes a Modrinth **Update** button.
  - Added real icons for installed **Mods, Resource Packs, Shader Packs, and Data Packs** (extracted directly from `.jar`/`.zip` metadata/`pack.png` with background Modrinth SHA-1 icon fetching and disk caching for packs without embedded icons).

### Fixes & Improvements
- **3D Skin Viewer Overhaul**: Fixed inverted face winding/drag rotation, enabled double-sided rendering for 2nd-layer 3D skin overlays (hat, jacket, sleeves, pants), normalized UVs for HD skins (`128×128`+), and fixed the `3D` badge positioning.
- **Skin Head Avatars Everywhere**: Replaced generic user icons in the top-right header pill and Accounts list with live pixelated Minecraft skin head avatars.
- **Complete 9-Language Translations**: Added full translations across all 9 supported languages for all new UI labels and skin manager status messages.

---

## AxyLauncher v0.5.1 — Что нового

### Новые возможности
- **Плавное перетаскивание 1:1 и кнопки «Выше / Ниже»**: инстансы и аккаунты можно плавно перетягивать за мышкой на любое количество позиций вверх и вниз (с курсором руки `grab`/`grabbing` и скрытием выделения на время перетаскивания), а также перемещать кнопками **«Выше / Ниже»** в боковых панелях.
- **Обновлённая вкладка аккаунтов**: чистые карточки с аватарками голов скинов (Microsoft, Ely.by, LittleSkin, Custom Yggdrasil и Offline), правая боковая панель действий (закрыта по умолчанию: 1-й клик открывает панель, 2-й клик или двойной клик выбирает аккаунт как игровой) и отдельное модальное окно **«Добавить аккаунт»** по кнопке снизу.
- **Менеджер скинов для всех аккаунтов + Офлайн-скины + переключатель `3D | 2D`**:
  - Кнопка смены скина теперь доступна для **всех** типов аккаунтов.
  - Для **Offline-аккаунтов** добавлен полноценный выбор скина (галерея, импорт по URL/нику/файлу, модель Classic/Slim, сброс) с автоматическим отображением скина в одиночной игре через встроенный локальный ресурспак (`AxyLauncher_OfflineSkin.zip`).
  - Для **Ely.by / LittleSkin / своего Yggdrasil** показывается 3D/2D предпросмотр текущего скина, кнопка **«Открыть сайт скинов»** и **«Обновить превью»**.
  - В окне просмотра скина добавлен переключатель **`3D | 2D`**.
- **Единый вид вкладок Ресурспаки / Шейдеры / Датапаки и иконки ассетов**:
  - В ресурспаках, шейдерах и датапаках скрыты папки и расширения файлов (`.zip`, `.jar`, `.disabled`), а также добавлена кнопка **«Обновить»** через Modrinth API.
  - Добавлены иконки для установленных **модов, ресурспаков, шейдеров и датапаков** (мгновенное извлечение встроенных иконок из `.jar`/`.zip` + фоновая подгрузка и кэширование недостающих иконок с Modrinth по SHA-1).

### Исправления и улучшения
- **Полное исправление 3D-просмотрщика скинов**: исправлено направление вращения мышкой и нормали граней, добавлен рендер второго слоя 3D-скинов (шляпа, куртка, рукава, штаны) и корректная поддержка HD-скинов (`128×128`+), исправлено расположение бейджа в окне скина.
- **Аватарки скинов в шапке и списке аккаунтов**: вместо стандартных иконок теперь отображаются головы скинов игроков для всех платформ.
- **Полные переводы на 9 языков**: переведены все новые элементы интерфейса и статусные сообщения менеджера скинов.
