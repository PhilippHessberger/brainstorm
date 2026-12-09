# Brainstorm – Projektregeln & Architektur

Dieses Repository enthält **Brainstorm**, eine performante Infinite-Canvas-Notiz- und Mindmap-App für Linux (Wayland) mit Stylus-Unterstützung und extremem Zoom (Level-of-Detail).

## Ziel-Hardware & Plattform
- **OS:** Ubuntu 24.04 LTS (Wayland)
- **Hardware:** AMD Ryzen 5 3500U + Radeon Vega iGPU (2019)
- **Input:** ELAN Stylus (Druckempfindlichkeit, Palm Rejection) + Touchscreen + Touchpad/Maus

## Architektur-Grenzen
Halte die Module strikt getrennt, damit Kernlogik ohne GUI testbar bleibt:
1. `core` – Weltkoordinaten (`f64`), Kamera/Viewport, Striche, Spatial Index (R-Tree), Level-of-Detail (LOD), Undo/Redo, Persistenz. **Keine** Abhängigkeit zu GTK oder GPU-APIs.
2. `renderer` – GPU-beschleunigtes Rendering (Floating Origin `f64 -> f32` relativ zur Kamera, Immediate-Overlay für aktiven Strich, LOD-Culling).
3. `ui` – GTK4-Fenster, Wayland-Stylus- & Touch-Events, Werkzeugleiste.

## Coding-Standards & Qualitäts-Gates
- **Sprache:** Rust (stabile Toolchain, Edition 2024 oder 2021).
- **Pflicht-Check vor jedem Commit:** `./scripts/check.sh` muss ohne Fehler durchlaufen:
  - `cargo fmt --all -- --check`
  - `cargo clippy --all-targets -- -D warnings`
  - `cargo test`
- Keine `unwrap()`/`expect()` im produktiven UI- oder Render-Code, wo Fehler sauber behandelt werden können.
- Performance-kritischer Code (Rendering, Spatial Queries, Input-Pfad) darf pro Frame keine unnötigen Heap-Allokationen erzeugen.

## Git-Konventionen
- Kleine, abgeschlossene Commits pro Feature/Meilenstein.
- Vor jedem größeren Commit ein kurzes Code-Review durchführen.
