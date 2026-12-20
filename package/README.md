# SidCraft packaging

One Bun + TypeScript project for all three platforms. The old `windows/`,
`macos/` and `linux/` packaging projects are now the platform modules under
`src/platforms/`.

## Recommended entry point

From the repository root:

```bash
bun run createPackage.ts
```

That builds the release binary for the current OS, then runs this project's
`build` command. On macOS, the packager builds both Apple Silicon and Intel
targets and combines them into a universal binary. The finished package is
written to the repository's `dist/` folder.

## Direct usage

Run these from the `package/` directory:

```bash
bun run build       # package for the current OS
bun run app         # macOS: SidCraft.app only
bun run dmg         # macOS: SidCraft.app + .dmg
bun run install-desktop    # Linux: install desktop entry and icons
bun run uninstall-desktop  # Linux: remove desktop integration
bun run help
bun run typecheck   # optional; run bun install first
```

`bun run build` on Linux also runs `cargo build --release` unless
`--skip-build` is passed or `SIDCRAFT_SKIP_CARGO_BUILD=1` is set. The root
`createPackage.ts` sets that environment variable because it has already built
the release binary.

## Outputs

| OS | Output in `dist/` |
| --- | --- |
| Windows | `SidCraft-<version>-windows-x86_64.zip` containing `sidcraft.exe` at the archive root |
| Linux | `SidCraft-<version>-linux-<arch>.AppImage` (`x86_64` or `aarch64`) |
| macOS | `dist/sidcraft-universal`, `SidCraft.app` and `SidCraft-<version>-macos-universal.dmg` |

The version is read from the `[package]` section of the root `Cargo.toml`.

## Platform requirements

### Windows

- Windows with PowerShell (`Compress-Archive`)
- `target/release/sidcraft.exe`

The ZIP is created with PowerShell; no external archive tool is needed.

### Linux

- Bun 1.4+ (`Bun.Image` generates the hicolor icon set)
- `target/release/sidcraft`
- Network access on the first AppImage build so `appimagetool` can be cached
  under `~/.cache/sidcraft/appimage-tools/`

No external bash scripts or image tools are used. The AppDir is assembled in
`target/appimage/SidCraft.AppDir/`, with `AppRun` as a direct symlink to the
binary.

When an AppImage starts, SidCraft automatically writes/refreshes
`~/.local/share/applications/sidcraft.desktop` pointing at that AppImage and
copies the bundled hicolor icons into `~/.local/share/icons/hicolor`, so the
dock/launcher shows the right icon and the app can be pinned. If the AppImage
is moved, the next launch updates the paths automatically. The explicit
`install` command does the same for the plain Cargo binary, refreshes the
desktop caches, and unpins SidCraft from GNOME favorites so it appears in the
Show Apps grid. `uninstall` reverses this. `XDG_DATA_HOME` and
`XDG_CACHE_HOME` are respected.

### macOS

- macOS with Xcode Command Line Tools (`sips`, `iconutil`, `codesign`, `hdiutil`)
- Rust toolchain (`rustup`, `cargo`) and `lipo`
- Rust targets `x86_64-apple-darwin` and `aarch64-apple-darwin` (installed by
  the packager)
- `icon/sidcraft.png` (a 1024×1024 source gives the sharpest icon)

The macOS packager builds both release targets, combines them as
`dist/sidcraft-universal`, and places that universal binary in
`SidCraft.app/Contents/MacOS/sidcraft`. The DMG filename includes `universal`
to make its architecture support explicit.

Options:

| Option | Description |
| --- | --- |
| `--no-sign` | Skip ad-hoc code signing |
| `--open` | Open the produced `.app` or `.dmg` |

The DMG is staged with an `/Applications` symlink. Ad-hoc signing is for local
use; distribution requires an Apple Developer ID and notarization.
