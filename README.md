**Language:** English | [Русский](README.ru.md)

<p align="center">
  <img src="packaging/axylauncher.svg" width="128" height="128" alt="AxyLauncher Logo" />
</p>

# AxyLauncher

A lightweight, native Minecraft launcher written in Rust with a Slint UI styled after Material Design 3, inspired by FreesmLauncher and Prism Launcher.

## Screenshots

<table>
  <tr>
    <td align="center">
      <img src="docs/screenshots/instances.png" alt="Instances view" width="100%" /><br />
      <sub><b>Instances</b></sub>
    </td>
    <td align="center">
      <img src="docs/screenshots/create_instance.png" alt="Create instance" width="100%" /><br />
      <sub><b>Create Instance</b></sub>
    </td>
  </tr>
  <tr>
    <td align="center">
      <img src="docs/screenshots/modpacks.png" alt="Modpack browser" width="100%" /><br />
      <sub><b>Modpacks</b></sub>
    </td>
    <td align="center">
      <img src="docs/screenshots/settings.png" alt="Settings" width="100%" /><br />
      <sub><b>Settings</b></sub>
    </td>
  </tr>
</table>

## Features

### Mod Loaders & Clients
- **Supported loaders:** Vanilla, Fabric, Quilt, Forge, NeoForge, LiteLoader, OptiFine, LabyMod 4, and Horizon (native Rust Minecraft client).
- **Custom loaders & components:** Add custom loader JARs, jarmods, Java agents, and JSON patches per instance.

### Instance Management
- **Prism-style workflow:** Group, search, sort, and smoothly drag-to-reorder instances (with Ready / Incomplete / Crashed status indicators and dedicated playtime badges).
- **Right-click context menu:** Quick actions directly from any instance card — launch, launch offline, stop game, edit, jump to mods or settings, open folder, copy, export, or delete.
- **Worlds & Servers management:** Manage singleplayer worlds (icons, NBT metadata, Play, `.zip` Backup/Restore, Datapacks) and multiplayer servers (`servers.dat`).
- **Multi-instance support:** Optional simultaneous launch of multiple game instances.
- **Shared Minecraft config:** Optional symlinked `options.txt` across selected instances to keep controls, graphics, and audio settings synchronized.
- **Import, export & migration:** Import `.mrpack` and `.zip` archives (with Zip Slip path-traversal protection), export instances to Prism / Freesm (`.zip`), CurseForge (`.zip`), or Modrinth (`.mrpack`), and migrate existing instances from external launchers.

### Content Catalog & Updates
- **Built-in browser:** Search and install mods, modpacks, resource packs, shaders, data packs, and worlds from Modrinth, CurseForge, FTB, ATLauncher, Technic, and Prism.
- **Smart content management:** Real icons for installed mods, resource packs, shaders, and data packs (from archive metadata, Modrinth, and CurseForge), automatic required dependency installation, conflict/duplicate detection, version picker, and one-click Refresh & Update buttons across all asset tabs.

### Accounts, Auth & Skins
- **Authentication:** Offline accounts (with Minecraft username validation), Microsoft (Device Code Flow), Ely.by, LittleSkin, and custom Yggdrasil servers, with automatic background token refresh and expired-session badges.
- **Authlib patchers:** Built-in support for `authlib-injector`, `unmojang/Loki`, and Custom `.jar` patchers with automatic downloads, custom arguments, and metadata prefetching.
- **3D & 2D Skin Viewer + Offline Skins:** Interactive 3D/2D Minecraft skin viewer (Classic & Slim models, 2nd-layer overlays, HD skins), Microsoft skin/cape upload, local singleplayer skin support for Offline accounts, and skin head avatars across the UI.

### Java, Performance & Diagnostics
- **Automatic Java management:** Detects system Java installations and automatically downloads matching Adoptium Temurin runtimes when required.
- **Per-instance overrides:** Custom RAM limits, JVM arguments, window size, environment variables, pre-launch / wrapper / post-exit commands, and Linux tweaks (X11 backend, Zink, discrete GPU, GameMode, MangoHud, system GLFW/OpenAL).
- **Live console & crash analyzer:** Always-English diagnostic logs, per-instance and global consoles with level filters, automatic crash cause diagnostics, and one-click log upload.
- **Screenshots:** Built-in screenshot viewer with automatic clipboard copy for new screenshots.

### Customization & Extras
- **Material Design 3 theming:** 7 built-in palettes (including Catppuccin Mocha and Rosé Pine), dynamic palette generation from any custom hex accent color, light and dark modes with smooth radial transition animation, and adjustable widget styles & fonts.
- **Backgrounds & transparent panels:** Custom background images for the launcher and/or instances list, optional "Hide panel backgrounds" mode for full wallpaper visibility across all views, procedural or custom cat packs, and optional snow effect.
- **Custom icons:** Built-in pixel-art icons, custom instance icons, icon packs, and custom launcher logo.
- **Discord Rich Presence:** Native IPC support on Linux (including Flatpak/Vesktop/Snap), macOS, and Windows, with detailed current-activity tracking (browsing instances, editing an instance, configuring launcher, playing) and a toggle to hide detailed activity.
- **System integration & updates:** System tray support (Linux & Windows), native file dialogs, built-in GitHub auto-updater (Windows `.exe`/`.msi`, Linux AppImage/Flatpak/`pacman`/`apt`/`dnf`/`zypper`, macOS `.dmg`), "What's New" release changelog viewer, and 9 UI languages (`ru`, `en`, `uk`, `es`, `fr`, `de`, `pl`, `zh`, `ja`).

## Installing

Prebuilt packages (`.exe`, `.msi`, `.AppImage`, `.deb`, `.rpm`, `.pacman`, `.flatpak`, `.dmg`) are available on [GitHub Releases](https://github.com/Xeone52670v3/AxyLauncher/releases).

On Linux, you can also install and update via the hosted Flatpak repository:

```bash
flatpak remote-add --user --if-not-exists axylauncher https://xeone52670v3.github.io/AxyLauncher/axylauncher.flatpakrepo
flatpak install --user -y axylauncher io.github.xeone52670v3.AxyLauncher
```

## Building from source

Install the Rust toolchain from [rustup.rs](https://rustup.rs). On Windows, you also need Desktop C++ Build Tools.

Build and run directly with Cargo:

```bash
cargo run --release
```

Platform build scripts are included in the repository root:

- **Linux binary** (outputs to `dist/linux/axylauncher`, supports `--offline` and `TARGET=...`):
  ```bash
  ./build_linux.sh
  ```
- **Linux AppImage** (outputs `AxyLauncher-x86_64.AppImage`):
  ```bash
  ./build_appimage.sh
  ```
- **macOS binary and `.app` bundle** (outputs to `dist/macos/`, supports `--universal` and `--offline`):
  ```bash
  ./build_macos.sh
  ```
- **Windows executable** (outputs `dist\windows\AxyLauncher.exe`, supports `--offline`):
  ```bat
  build_windows.bat
  ```

## License

Licensed under the [Mozilla Public License 2.0 (MPL-2.0)](LICENSE).
