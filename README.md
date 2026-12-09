# Brainstorm

Eine performante **Infinite-Canvas-Notiz- und Mindmap-App** in Rust mit GPU-beschleunigtem Rendering (OpenGL 3.3), Stylus-Unterstützung (Druckempfindlichkeit & Palm Rejection), extremem Zoom über 12 Größenordnungen sowie eingebettetem PDF- und Bild-Support.

## Features

- **Infinite Canvas & Extrem-Zoom:** 64-Bit-Weltkoordinaten (`f64`) über 12 Größenordnungen (`1e-5x` bis `1e7x`), adaptives GPU-Punktraster und sanftes Zoom-Ausfaden übergroßer Ebenen.
- **GPU-Rendering (OpenGL 3.3):** Instanced SDF-Capsules (mathematisch runde Punkte & Linienenden) und R-Tree Spatial Index (`rstar`) für hunderttausende Striche bei geringer Latenz.
- **Stylus & Touch:** Native Druckempfindlichkeit, Palm Rejection, automatische Cursor-Ausblendung, 2-Finger-Panning + Pinch-to-Zoom, Stylus-Radierer (1. Knopf) und Undo (2. Knopf).
- **PDF- & Bild-Import:** PDFs (mehrseitig, asynchrones Background-Rendering mit 256-MiB-VRAM-LRU-Cache) sowie PNG, JPEG, WebP, BMP und GIF per Dialog (`Strg+I`) oder Drag & Drop; frei verschieb-, skalier- und rotierbar (`V`).
- **Honeycomb-Floating-Toolbars:** Scharfkantige, hintergrundfreie 2D-Hexagon-Toolbars mit Edit-Modus (Rechtsklick), Drag & Drop zum Umordnen/Aufteilen/Mergen, Verstecken-Ablage, Doppelklick-Orientierungswechsel, dynamischen Custom-Farb-Tiles und anpassbarem Farbschema.
- **Lokale `.brainstorm`-Dateien:** Kompaktes SQLite-Format inkl. eingebetteter Medien und Kamera-Position.

## Architektur

- `crates/core` (`brainstorm-core`): Weltkoordinaten (`f64`), Kamera, Striche, R-Tree Spatial Index, Medien-Modell, Undo/Redo, SQLite-Persistenz. Keine GTK- oder GPU-Abhängigkeiten.
- `crates/renderer` (`brainstorm-renderer`): OpenGL 3.3 GPU-Renderer (SDF-Capsules, GPU-Dot-Grid, Textur-Quads, VRAM-LRU-Cache), LOD-Klassifizierung, asynchroner PDF-Worker.
- `crates/ui` (`brainstorm-ui`): GTK4-Fenster (`GLArea`), Stylus-/Touch-/Scroll-Gesten, Honeycomb-Toolbars, Theme-System, Dateidialoge & Drag & Drop.

## Voraussetzungen & Build (Ubuntu 24.04 / Linux)

```bash
sudo apt update && sudo apt install -y libgtk-4-dev libwayland-dev poppler-utils
```

```bash
# Qualitäts-Checks (fmt, clippy, tests)
./scripts/check.sh

# Release-Build starten
cargo run --release

# Als Desktop-App inkl. .brainstorm-Dateizuordnung installieren
./scripts/install-desktop.sh
```

## Voraussetzungen & Build (Windows / MSYS2 UCRT64)

```powershell
# MSYS2 installieren
winget install --id MSYS2.MSYS2 -e --source winget

# UCRT64-Toolchain, Rust, GTK4, pkg-config, Poppler & Icons installieren
C:\msys64\usr\bin\bash.exe -lc "pacman -Syu --noconfirm && pacman -S --needed --noconfirm mingw-w64-ucrt-x86_64-toolchain mingw-w64-ucrt-x86_64-rust mingw-w64-ucrt-x86_64-gtk4 mingw-w64-ucrt-x86_64-pkgconf mingw-w64-ucrt-x86_64-poppler mingw-w64-ucrt-x86_64-adwaita-icon-theme"
```

```powershell
# Qualitäts-Checks (fmt, clippy, tests)
$env:PATH = "C:\msys64\ucrt64\bin;$env:PATH"
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# Portables Windows-Bundle inkl. DLLs & Poppler bauen (optional mit -RegisterFileAssoc)
.\scripts\package-windows.ps1 -RegisterFileAssoc
```

## Wichtigste Tastenkürzel

| Kürzel | Aktion |
| :--- | :--- |
| `P` / `E` / `V` | Stift / Radierer / Auswählen (Bilder & PDFs) |
| `1`–`7` | Farb-Presets |
| `Strg+Z` / `Strg+Y` | Rückgängig / Wiederholen |
| `Strg+O` / `Strg+S` / `Strg+Shift+S` | Öffnen / Speichern / Speichern unter |
| `Strg+I` | PDF oder Bild einfügen |
| `F11` | Vollbild ein/aus |
| `+` / `-` / `0` | Zoomen / Ansicht zurücksetzen |
| `Leertaste + Ziehen` | Verschieben (Panning) |
| `Rechtsklick auf Toolbar` | Honeycomb-Toolbar-Edit-Modus |
| `Doppelklick auf ⋮⋮` | Toolbar horizontal/vertikal kippen |

## Lizenz

[MIT](LICENSE)
