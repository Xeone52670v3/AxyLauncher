# Project Rules (AxyLauncher)

## UI Copy Style
- Write short, clean **title + plain description** in UI cards, buttons, and settings.
- Do **not** describe internal implementation details, supported file formats, or technical mechanics in user-facing UI descriptions.
  - Good: `Updates` / `Check and install updates`
  - Bad: `Updates (GitHub)` / `Check and install updates via GitHub Releases (Windows MSI/EXE, Linux AppImage/Flatpak, macOS DMG; Linux system packages are updated manually).`

## Versioning (`x.y.z`)
- `x` — major milestone when the launcher is 100% ready / huge changes.
- `y` — significant feature updates.
- `z` — minor fixes.
- **Auto-bump on commit**: Whenever the user asks to make a commit, automatically increment `z` by `+1` (e.g. `0.2.1` → `0.2.2`) across `Cargo.toml`, `Cargo.lock`, `src/updater.rs` (`APP_VERSION`), `ui/main.slint` (`app-version`), and `.github/workflows/main.yml` (`default` tag), unless the user specifies otherwise.
