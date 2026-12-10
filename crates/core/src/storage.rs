use crate::{
    BBox, Camera, CanvasState, MediaAsset, MediaItem, MediaKind, Stroke, StrokeColor, UndoAction,
    WorldPoint,
};
use rusqlite::{params, Connection, OptionalExtension};
use std::path::Path;

const SCHEMA_VERSION: &str = "1";
const POINT_BYTES: usize = 20;
const MAX_PERSISTED_HISTORY: usize = 100;

const SCHEMA_SQL: &str = "
CREATE TABLE IF NOT EXISTS meta (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS strokes (
    id INTEGER PRIMARY KEY,
    base_width REAL NOT NULL,
    color_r REAL NOT NULL,
    color_g REAL NOT NULL,
    color_b REAL NOT NULL,
    min_x REAL NOT NULL,
    min_y REAL NOT NULL,
    max_x REAL NOT NULL,
    max_y REAL NOT NULL,
    points BLOB NOT NULL
);
CREATE TABLE IF NOT EXISTS media_assets (
    id INTEGER PRIMARY KEY,
    mime TEXT NOT NULL,
    data BLOB NOT NULL
);
CREATE TABLE IF NOT EXISTS media_items (
    id INTEGER PRIMARY KEY,
    asset_id INTEGER NOT NULL,
    kind TEXT NOT NULL,
    page_index INTEGER NOT NULL,
    x REAL NOT NULL,
    y REAL NOT NULL,
    width REAL NOT NULL,
    height REAL NOT NULL,
    rotation REAL NOT NULL DEFAULT 0.0
);
CREATE TABLE IF NOT EXISTS history (
    stack TEXT NOT NULL,
    seq INTEGER NOT NULL,
    payload TEXT NOT NULL,
    PRIMARY KEY (stack, seq)
);
";

fn encode_points_into(stroke: &Stroke, out: &mut Vec<u8>) {
    out.clear();
    out.reserve(stroke.points.len() * POINT_BYTES);
    for pt in &stroke.points {
        out.extend_from_slice(&pt.pos.x.to_le_bytes());
        out.extend_from_slice(&pt.pos.y.to_le_bytes());
        out.extend_from_slice(&pt.pressure.to_le_bytes());
    }
}

fn decode_points(blob: &[u8], stroke: &mut Stroke) -> Result<(), String> {
    let (chunks, remainder) = blob.as_chunks::<POINT_BYTES>();
    if !remainder.is_empty() {
        return Err(format!(
            "Ungültige Punkte-BLOB-Länge {}: kein Vielfaches von {POINT_BYTES} Bytes",
            blob.len()
        ));
    }
    stroke.points.reserve(chunks.len());
    for chunk in chunks {
        let x = f64::from_le_bytes([
            chunk[0], chunk[1], chunk[2], chunk[3], chunk[4], chunk[5], chunk[6], chunk[7],
        ]);
        let y = f64::from_le_bytes([
            chunk[8], chunk[9], chunk[10], chunk[11], chunk[12], chunk[13], chunk[14], chunk[15],
        ]);
        let pressure = f32::from_le_bytes([chunk[16], chunk[17], chunk[18], chunk[19]]);
        stroke.push_point(WorldPoint::new(x, y), pressure);
    }
    Ok(())
}

/// Saves `state` to a local `.brainstorm` SQLite database at `path`.
pub fn save_board(path: &Path, state: &CanvasState) -> Result<(), String> {
    let mut conn = Connection::open(path).map_err(|e| {
        format!(
            "SQLite-Datei '{}' konnte nicht geöffnet werden: {e}",
            path.display()
        )
    })?;

    conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;")
        .map_err(|e| format!("PRAGMA-Konfiguration fehlgeschlagen: {e}"))?;

    let tx = conn
        .transaction()
        .map_err(|e| format!("Transaktion konnte nicht gestartet werden: {e}"))?;

    tx.execute_batch(SCHEMA_SQL)
        .map_err(|e| format!("Schema-Erstellung fehlgeschlagen: {e}"))?;

    if !table_has_column(&tx, "media_items", "rotation")? {
        tx.execute(
            "ALTER TABLE media_items ADD COLUMN rotation REAL NOT NULL DEFAULT 0.0",
            [],
        )
        .map_err(|e| {
            format!("Migration der Tabelle 'media_items' (rotation) fehlgeschlagen: {e}")
        })?;
    }

    let cam_x = state.camera.center.x.to_string();
    let cam_y = state.camera.center.y.to_string();
    let cam_zoom = state.camera.zoom.to_string();

    upsert_meta_entries(
        &tx,
        &[
            ("schema_version", SCHEMA_VERSION),
            ("camera_x", cam_x.as_str()),
            ("camera_y", cam_y.as_str()),
            ("camera_zoom", cam_zoom.as_str()),
        ],
    )?;

    tx.execute("DELETE FROM strokes", [])
        .map_err(|e| format!("Leeren der Tabelle 'strokes' fehlgeschlagen: {e}"))?;

    let mut strokes: Vec<&Stroke> = state.strokes_iter().collect();
    strokes.sort_unstable_by_key(|s| s.id);

    {
        let mut insert_stmt = tx
            .prepare_cached(
                "INSERT INTO strokes (
                    id, base_width, color_r, color_g, color_b,
                    min_x, min_y, max_x, max_y, points
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            )
            .map_err(|e| format!("Stroke-Insert-Statement fehlgeschlagen: {e}"))?;

        let mut blob = Vec::new();
        for stroke in strokes {
            let id_i64 = stroke.id as i64;
            let bounds = stroke.bounds.unwrap_or(BBox {
                min_x: 0.0,
                min_y: 0.0,
                max_x: 0.0,
                max_y: 0.0,
            });
            encode_points_into(stroke, &mut blob);

            insert_stmt
                .execute(params![
                    id_i64,
                    stroke.base_width,
                    stroke.color.r as f64,
                    stroke.color.g as f64,
                    stroke.color.b as f64,
                    bounds.min_x,
                    bounds.min_y,
                    bounds.max_x,
                    bounds.max_y,
                    blob.as_slice(),
                ])
                .map_err(|e| format!("Einfügen von Strich {} fehlgeschlagen: {e}", stroke.id))?;
        }
    }

    tx.execute("DELETE FROM media_items", [])
        .map_err(|e| format!("Leeren der Tabelle 'media_items' fehlgeschlagen: {e}"))?;
    tx.execute("DELETE FROM media_assets", [])
        .map_err(|e| format!("Leeren der Tabelle 'media_assets' fehlgeschlagen: {e}"))?;

    let referenced_asset_ids = state.referenced_media_asset_ids();
    let mut assets: Vec<&MediaAsset> = state
        .media_assets()
        .iter()
        .filter(|a| referenced_asset_ids.contains(&a.id))
        .collect();
    assets.sort_unstable_by_key(|a| a.id);

    {
        let mut insert_asset = tx
            .prepare_cached("INSERT INTO media_assets (id, mime, data) VALUES (?1, ?2, ?3)")
            .map_err(|e| format!("MediaAsset-Insert-Statement fehlgeschlagen: {e}"))?;

        for asset in assets {
            let id_i64 = asset.id as i64;
            insert_asset
                .execute(params![id_i64, asset.mime.as_str(), asset.data.as_slice()])
                .map_err(|e| format!("Einfügen von MediaAsset {} fehlgeschlagen: {e}", asset.id))?;
        }
    }

    let mut media_items: Vec<&MediaItem> = state.media_items().iter().collect();
    media_items.sort_unstable_by_key(|m| m.id);

    {
        let mut insert_item = tx
            .prepare_cached(
                "INSERT INTO media_items (
                    id, asset_id, kind, page_index, x, y, width, height, rotation
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            )
            .map_err(|e| format!("MediaItem-Insert-Statement fehlgeschlagen: {e}"))?;

        for item in media_items {
            let id_i64 = item.id as i64;
            let asset_id_i64 = item.asset_id as i64;
            let (kind_str, page_index_i64) = match item.kind {
                MediaKind::Image => ("image", 0_i64),
                MediaKind::PdfPage { page_index } => ("pdf_page", i64::from(page_index)),
            };
            insert_item
                .execute(params![
                    id_i64,
                    asset_id_i64,
                    kind_str,
                    page_index_i64,
                    item.x,
                    item.y,
                    item.width,
                    item.height,
                    item.rotation,
                ])
                .map_err(|e| format!("Einfügen von MediaItem {} fehlgeschlagen: {e}", item.id))?;
        }
    }

    tx.execute("DELETE FROM history", [])
        .map_err(|e| format!("Leeren der Tabelle 'history' fehlgeschlagen: {e}"))?;

    {
        let mut insert_history = tx
            .prepare_cached("INSERT INTO history (stack, seq, payload) VALUES (?1, ?2, ?3)")
            .map_err(|e| format!("History-Insert-Statement fehlgeschlagen: {e}"))?;

        for (stack_name, entries) in [("undo", state.undo_stack()), ("redo", state.redo_stack())] {
            let start = entries.len().saturating_sub(MAX_PERSISTED_HISTORY);
            for (seq, action) in entries[start..].iter().enumerate() {
                let seq_i64 = i64::try_from(seq)
                    .map_err(|_| format!("History-Sequenz {seq} überschreitet i64-Bereich"))?;
                let payload = serde_json::to_string(action).map_err(|e| {
                    format!("History-Serialisierung ({stack_name}/{seq}) fehlgeschlagen: {e}")
                })?;
                insert_history
                    .execute(params![stack_name, seq_i64, payload])
                    .map_err(|e| {
                        format!("Einfügen von History ({stack_name}/{seq}) fehlgeschlagen: {e}")
                    })?;
            }
        }
    }

    tx.commit()
        .map_err(|e| format!("Commit der Speicher-Transaktion fehlgeschlagen: {e}"))?;

    Ok(())
}

fn upsert_meta_entries(
    tx: &rusqlite::Transaction<'_>,
    entries: &[(&str, &str)],
) -> Result<(), String> {
    let mut meta_stmt = tx
        .prepare_cached("INSERT OR REPLACE INTO meta (key, value) VALUES (?1, ?2)")
        .map_err(|e| format!("Meta-Statement fehlgeschlagen: {e}"))?;

    for (key, value) in entries {
        meta_stmt
            .execute(params![key, value])
            .map_err(|e| format!("Meta-Schreiben für '{key}' fehlgeschlagen: {e}"))?;
    }
    Ok(())
}

/// Updates only `camera_x`, `camera_y`, and `camera_zoom` in an existing `.brainstorm` SQLite file.
pub fn save_camera_only(path: &Path, camera: &Camera) -> Result<(), String> {
    if !path.exists() {
        return Err(format!("Datei '{}' existiert nicht", path.display()));
    }

    let mut conn = Connection::open(path).map_err(|e| {
        format!(
            "SQLite-Datei '{}' konnte nicht geöffnet werden: {e}",
            path.display()
        )
    })?;

    let tx = conn
        .transaction()
        .map_err(|e| format!("Transaktion konnte nicht gestartet werden: {e}"))?;

    let cam_x = camera.center.x.to_string();
    let cam_y = camera.center.y.to_string();
    let cam_zoom = camera.zoom.to_string();

    upsert_meta_entries(
        &tx,
        &[
            ("camera_x", cam_x.as_str()),
            ("camera_y", cam_y.as_str()),
            ("camera_zoom", cam_zoom.as_str()),
        ],
    )?;

    tx.commit()
        .map_err(|e| format!("Commit der Kamera-Transaktion fehlgeschlagen: {e}"))?;

    Ok(())
}

fn table_exists(conn: &Connection, table_name: &str) -> Result<bool, String> {
    let found: Option<String> = conn
        .query_row(
            "SELECT name FROM sqlite_master WHERE type='table' AND name=?1",
            [table_name],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| format!("Schema-Prüfung für '{table_name}' fehlgeschlagen: {e}"))?;
    Ok(found.is_some())
}

fn table_has_column(
    conn: &Connection,
    table_name: &str,
    column_name: &str,
) -> Result<bool, String> {
    let sql = format!("PRAGMA table_info({table_name})");
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| format!("PRAGMA table_info für '{table_name}' fehlgeschlagen: {e}"))?;
    let mut rows = stmt.query([]).map_err(|e| {
        format!("Lesen von PRAGMA table_info für '{table_name}' fehlgeschlagen: {e}")
    })?;
    while let Some(row) = rows.next().map_err(|e| {
        format!("Iterieren von PRAGMA table_info für '{table_name}' fehlgeschlagen: {e}")
    })? {
        let name: String = row
            .get(1)
            .map_err(|e| format!("Spaltenname aus PRAGMA table_info ungültig: {e}"))?;
        if name == column_name {
            return Ok(true);
        }
    }
    Ok(false)
}

fn read_meta_f64(conn: &Connection, key: &str) -> Option<f64> {
    let val: Option<String> = conn
        .query_row("SELECT value FROM meta WHERE key = ?1", [key], |row| {
            row.get(0)
        })
        .optional()
        .ok()
        .flatten();
    val.and_then(|s| s.parse::<f64>().ok())
        .filter(|v| v.is_finite())
}

/// Loads a `CanvasState` from a local `.brainstorm` SQLite database at `path`.
pub fn load_board(path: &Path) -> Result<CanvasState, String> {
    if !path.exists() {
        return Err(format!("Datei '{}' existiert nicht", path.display()));
    }

    let conn = Connection::open(path).map_err(|e| {
        format!(
            "SQLite-Datei '{}' konnte nicht geöffnet werden: {e}",
            path.display()
        )
    })?;

    let version: Option<String> = conn
        .query_row(
            "SELECT value FROM meta WHERE key = 'schema_version'",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| {
            format!("Ungültige Brainstorm-Datei (meta-Tabelle fehlt oder beschädigt): {e}")
        })?;

    match version.as_deref() {
        Some(SCHEMA_VERSION) => {}
        Some(other) => {
            return Err(format!(
                "Nicht unterstützte Schema-Version '{other}' (erwartet '{SCHEMA_VERSION}')"
            ));
        }
        None => {
            return Err("Fehlende 'schema_version' in meta-Tabelle".to_string());
        }
    }

    let default_cam = Camera::default();
    let cam_x = read_meta_f64(&conn, "camera_x").unwrap_or(default_cam.center.x);
    let cam_y = read_meta_f64(&conn, "camera_y").unwrap_or(default_cam.center.y);
    let cam_zoom = read_meta_f64(&conn, "camera_zoom")
        .filter(|&z| z > 0.0)
        .unwrap_or(default_cam.zoom);
    let camera = Camera::new(WorldPoint::new(cam_x, cam_y), cam_zoom);

    let mut stmt = conn
        .prepare(
            "SELECT id, base_width, color_r, color_g, color_b, points FROM strokes ORDER BY id ASC",
        )
        .map_err(|e| format!("Abfrage der strokes-Tabelle fehlgeschlagen: {e}"))?;

    let mut rows = stmt
        .query([])
        .map_err(|e| format!("Lesen der strokes-Tabelle fehlgeschlagen: {e}"))?;

    let mut loaded_strokes = Vec::new();
    while let Some(row) = rows
        .next()
        .map_err(|e| format!("Fehler beim Iterieren der Striche: {e}"))?
    {
        let id_i64: i64 = row
            .get(0)
            .map_err(|e| format!("Ungültige Strich-ID: {e}"))?;
        let id = id_i64 as u64;
        let base_width: f64 = row
            .get(1)
            .map_err(|e| format!("Ungültige Strichbreite für ID {id}: {e}"))?;
        let r: f64 = row
            .get(2)
            .map_err(|e| format!("Ungültiger Rot-Kanal für ID {id}: {e}"))?;
        let g: f64 = row
            .get(3)
            .map_err(|e| format!("Ungültiger Grün-Kanal für ID {id}: {e}"))?;
        let b: f64 = row
            .get(4)
            .map_err(|e| format!("Ungültiger Blau-Kanal für ID {id}: {e}"))?;
        let blob: Vec<u8> = row
            .get(5)
            .map_err(|e| format!("Ungültige Punkt-Daten für ID {id}: {e}"))?;

        let mut stroke =
            Stroke::with_color(base_width, StrokeColor::new(r as f32, g as f32, b as f32));
        stroke.id = id;
        decode_points(&blob, &mut stroke)?;
        loaded_strokes.push(stroke);
    }
    loaded_strokes.sort_unstable_by_key(|s| s.id);

    let (loaded_assets, loaded_items) =
        if table_exists(&conn, "media_assets")? && table_exists(&conn, "media_items")? {
            let mut asset_stmt = conn
                .prepare("SELECT id, mime, data FROM media_assets ORDER BY id ASC")
                .map_err(|e| format!("Abfrage der media_assets-Tabelle fehlgeschlagen: {e}"))?;
            let mut asset_rows = asset_stmt
                .query([])
                .map_err(|e| format!("Lesen der media_assets-Tabelle fehlgeschlagen: {e}"))?;

            let mut assets = Vec::new();
            while let Some(row) = asset_rows
                .next()
                .map_err(|e| format!("Fehler beim Iterieren der MediaAssets: {e}"))?
            {
                let id_i64: i64 = row
                    .get(0)
                    .map_err(|e| format!("Ungültige MediaAsset-ID: {e}"))?;
                let id = id_i64 as u64;
                let mime: String = row
                    .get(1)
                    .map_err(|e| format!("Ungültiger MIME-Typ für MediaAsset {id}: {e}"))?;
                let data: Vec<u8> = row
                    .get(2)
                    .map_err(|e| format!("Ungültige Daten für MediaAsset {id}: {e}"))?;
                assets.push(MediaAsset { id, mime, data });
            }

            let has_rotation = table_has_column(&conn, "media_items", "rotation")?;
            let item_sql = if has_rotation {
                "SELECT id, asset_id, kind, page_index, x, y, width, height, rotation
                 FROM media_items ORDER BY id ASC"
            } else {
                "SELECT id, asset_id, kind, page_index, x, y, width, height
                 FROM media_items ORDER BY id ASC"
            };
            let mut item_stmt = conn
                .prepare(item_sql)
                .map_err(|e| format!("Abfrage der media_items-Tabelle fehlgeschlagen: {e}"))?;
            let mut item_rows = item_stmt
                .query([])
                .map_err(|e| format!("Lesen der media_items-Tabelle fehlgeschlagen: {e}"))?;

            let mut items = Vec::new();
            while let Some(row) = item_rows
                .next()
                .map_err(|e| format!("Fehler beim Iterieren der MediaItems: {e}"))?
            {
                let id_i64: i64 = row
                    .get(0)
                    .map_err(|e| format!("Ungültige MediaItem-ID: {e}"))?;
                let id = id_i64 as u64;
                let asset_id_i64: i64 = row
                    .get(1)
                    .map_err(|e| format!("Ungültige asset_id für MediaItem {id}: {e}"))?;
                let asset_id = asset_id_i64 as u64;
                let kind_str: String = row
                    .get(2)
                    .map_err(|e| format!("Ungültiger Media-Typ für MediaItem {id}: {e}"))?;
                let page_index_i64: i64 = row
                    .get(3)
                    .map_err(|e| format!("Ungültiger page_index für MediaItem {id}: {e}"))?;
                let kind = match kind_str.as_str() {
                    "image" => MediaKind::Image,
                    "pdf_page" => {
                        let page_index = u32::try_from(page_index_i64).map_err(|_| {
                            format!("Ungültiger page_index {page_index_i64} für MediaItem {id}")
                        })?;
                        MediaKind::PdfPage { page_index }
                    }
                    other => {
                        return Err(format!(
                            "Unbekannter Media-Typ '{other}' für MediaItem {id}"
                        ));
                    }
                };
                let x: f64 = row
                    .get(4)
                    .map_err(|e| format!("Ungültige x-Position für MediaItem {id}: {e}"))?;
                let y: f64 = row
                    .get(5)
                    .map_err(|e| format!("Ungültige y-Position für MediaItem {id}: {e}"))?;
                let width: f64 = row
                    .get(6)
                    .map_err(|e| format!("Ungültige Breite für MediaItem {id}: {e}"))?;
                let height: f64 = row
                    .get(7)
                    .map_err(|e| format!("Ungültige Höhe für MediaItem {id}: {e}"))?;
                let rotation: f64 = if has_rotation {
                    row.get(8)
                        .map_err(|e| format!("Ungültige Rotation für MediaItem {id}: {e}"))?
                } else {
                    0.0
                };

                items.push(MediaItem {
                    id,
                    asset_id,
                    kind,
                    x,
                    y,
                    width,
                    height,
                    rotation,
                });
            }

            (assets, items)
        } else {
            (Vec::new(), Vec::new())
        };

    let mut state =
        CanvasState::from_loaded_with_media(loaded_strokes, loaded_assets, loaded_items, camera);

    if table_exists(&conn, "history")? {
        let mut undo = Vec::new();
        let mut redo = Vec::new();
        if let Ok(mut hist_stmt) =
            conn.prepare("SELECT stack, payload FROM history ORDER BY seq ASC")
        {
            if let Ok(mut hist_rows) = hist_stmt.query([]) {
                while let Ok(Some(row)) = hist_rows.next() {
                    let Ok(stack) = row.get::<_, String>(0) else {
                        continue;
                    };
                    let Ok(payload) = row.get::<_, String>(1) else {
                        continue;
                    };
                    let Ok(action) = serde_json::from_str::<UndoAction>(&payload) else {
                        continue;
                    };
                    match stack.as_str() {
                        "undo" => undo.push(action),
                        "redo" => redo.push(action),
                        _ => {}
                    }
                }
            }
        }
        state.set_history_stacks(undo, redo);
    }

    Ok(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp_board_path(test_name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "brainstorm_{test_name}_{}.brainstorm",
            std::process::id()
        ))
    }

    fn cleanup_sqlite_files(path: &Path) {
        let _ = std::fs::remove_file(path);
        let wal = PathBuf::from(format!("{}-wal", path.display()));
        let shm = PathBuf::from(format!("{}-shm", path.display()));
        let _ = std::fs::remove_file(wal);
        let _ = std::fs::remove_file(shm);
    }

    #[test]
    fn test_save_and_load_roundtrip() {
        let path = temp_board_path("roundtrip");
        cleanup_sqlite_files(&path);

        let mut state = CanvasState::new();
        state.camera = Camera::new(WorldPoint::new(42.125, -9876.54321), 250.0);

        // Stroke 1: tiny coordinates (1e-5) in BLUE
        state.begin_stroke_colored(
            0.0002,
            StrokeColor::BLUE,
            WorldPoint::new(1e-5, -2e-5),
            0.25,
        );
        state.append_point(WorldPoint::new(3e-5, 4e-5), 0.75);
        state.end_stroke();

        // Stroke 2: deleted stroke in RED
        state.begin_stroke_colored(4.0, StrokeColor::RED, WorldPoint::new(50.0, 50.0), 0.5);
        state.append_point(WorldPoint::new(60.0, 60.0), 0.8);
        state.end_stroke();
        let deleted_id = state
            .strokes_iter()
            .find(|s| s.color == StrokeColor::RED)
            .unwrap()
            .id;
        assert!(state.remove_stroke(deleted_id).is_some());

        // Stroke 3: huge coordinates (1e6) in PURPLE
        state.begin_stroke_colored(12.5, StrokeColor::PURPLE, WorldPoint::new(1e6, -1e6), 0.15);
        state.append_point(WorldPoint::new(1_000_250.75, -999_800.125), 0.95);
        state.end_stroke();

        save_board(&path, &state).expect("save_board should succeed");
        let loaded = load_board(&path).expect("load_board should succeed");

        assert_eq!(loaded.camera.center.x, state.camera.center.x);
        assert_eq!(loaded.camera.center.y, state.camera.center.y);
        assert_eq!(loaded.camera.zoom, state.camera.zoom);
        assert_eq!(loaded.stroke_count(), 2);

        let orig_strokes: Vec<&Stroke> = {
            let mut v: Vec<&Stroke> = state.strokes_iter().collect();
            v.sort_by_key(|s| s.id);
            v
        };
        let loaded_strokes: Vec<&Stroke> = {
            let mut v: Vec<&Stroke> = loaded.strokes_iter().collect();
            v.sort_by_key(|s| s.id);
            v
        };

        assert_eq!(loaded_strokes.len(), orig_strokes.len());
        for (orig, got) in orig_strokes.iter().zip(loaded_strokes.iter()) {
            assert_eq!(got.id, orig.id);
            assert_eq!(got.base_width, orig.base_width);
            assert_eq!(got.color, orig.color);
            assert_eq!(got.points.len(), orig.points.len());
            for (p_orig, p_got) in orig.points.iter().zip(got.points.iter()) {
                assert_eq!(p_got.pos.x, p_orig.pos.x);
                assert_eq!(p_got.pos.y, p_orig.pos.y);
                assert_eq!(p_got.pressure, p_orig.pressure);
            }
        }

        // Verify RTree query_viewport finds the exact stroke near (1e6, -1e6)
        let vp = BBox {
            min_x: 999_000.0,
            min_y: -1_001_000.0,
            max_x: 1_001_000.0,
            max_y: -999_000.0,
        };
        let found: Vec<&Stroke> = loaded.query_viewport(vp).collect();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].color, StrokeColor::PURPLE);

        // Verify tiny stroke is also found around origin
        let tiny_vp = BBox {
            min_x: -1e-4,
            min_y: -1e-4,
            max_x: 1e-4,
            max_y: 1e-4,
        };
        let tiny_found: Vec<&Stroke> = loaded.query_viewport(tiny_vp).collect();
        assert_eq!(tiny_found.len(), 1);
        assert_eq!(tiny_found[0].color, StrokeColor::BLUE);

        cleanup_sqlite_files(&path);
    }

    #[test]
    fn test_save_and_load_5k_strokes() {
        let path = temp_board_path("5k_strokes");
        cleanup_sqlite_files(&path);

        let mut state = CanvasState::new();
        state.generate_stress_test_strokes(5_000);
        assert_eq!(state.stroke_count(), 5_000);

        save_board(&path, &state).expect("save_board 5k should succeed");
        let loaded = load_board(&path).expect("load_board 5k should succeed");

        assert_eq!(loaded.stroke_count(), 5_000);

        let vp = BBox {
            min_x: -50.0,
            min_y: -50.0,
            max_x: 50.0,
            max_y: 50.0,
        };
        let count = loaded.query_viewport(vp).count();
        assert!(
            count > 0 && count < 5_000,
            "Unexpected query count: {count}"
        );

        cleanup_sqlite_files(&path);
    }

    #[test]
    fn test_decode_invalid_blob_length() {
        let mut stroke = Stroke::new(2.0);
        let invalid = vec![0_u8; 19];
        assert!(decode_points(&invalid, &mut stroke).is_err());
    }

    #[test]
    fn test_save_and_load_with_media() {
        let path = temp_board_path("with_media");
        cleanup_sqlite_files(&path);

        let mut state = CanvasState::new();
        state.camera = Camera::new(WorldPoint::new(150.0, 250.0), 1.5);

        // Add strokes
        state.begin_stroke_colored(3.0, StrokeColor::ORANGE, WorldPoint::new(10.0, 20.0), 0.6);
        state.append_point(WorldPoint::new(120.0, 45.0), 0.9);
        state.end_stroke();

        // Add an image asset + item (and rotate it)
        let png_bytes = vec![0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 42, 99];
        let img_asset_id = state.add_media_asset("image/png".to_string(), png_bytes.clone());
        let img_ids = state.add_media_items_with_undo(vec![(
            img_asset_id,
            MediaKind::Image,
            -50.0,
            100.0,
            640.0,
            480.0,
        )]);
        state.media_item_mut(img_ids[0]).unwrap().rotation = 0.75;

        // Add a 2-page PDF asset + 2 MediaItems
        let pdf_bytes = b"%PDF-1.7\n1 0 obj\n<< /Type /Catalog >>\nendobj\n%%EOF".to_vec();
        let pdf_asset_id = state.add_media_asset("application/pdf".to_string(), pdf_bytes.clone());
        state.add_media_items_with_undo(vec![
            (
                pdf_asset_id,
                MediaKind::PdfPage { page_index: 1 },
                700.0,
                0.0,
                595.0,
                842.0,
            ),
            (
                pdf_asset_id,
                MediaKind::PdfPage { page_index: 2 },
                700.0,
                862.0,
                595.0,
                842.0,
            ),
        ]);

        // Also add an unreferenced asset (e.g. from an undone insert) to verify only referenced assets are persisted
        let _unreferenced_id =
            state.add_media_asset("image/jpeg".to_string(), vec![0xFF, 0xD8, 0xFF]);

        save_board(&path, &state).expect("save_board with media should succeed");
        let loaded = load_board(&path).expect("load_board with media should succeed");

        assert_eq!(loaded.stroke_count(), 1);
        let loaded_stroke = loaded.strokes_iter().next().unwrap();
        assert_eq!(loaded_stroke.color, StrokeColor::ORANGE);
        assert_eq!(loaded_stroke.points.len(), 2);

        assert_eq!(loaded.media_assets().len(), 2);
        let got_img_asset = loaded.media_asset(img_asset_id).unwrap();
        assert_eq!(got_img_asset.mime, "image/png");
        assert_eq!(got_img_asset.data, png_bytes);

        let got_pdf_asset = loaded.media_asset(pdf_asset_id).unwrap();
        assert_eq!(got_pdf_asset.mime, "application/pdf");
        assert_eq!(got_pdf_asset.data, pdf_bytes);

        assert_eq!(loaded.media_items().len(), 3);
        assert_eq!(
            loaded.media_items()[0],
            MediaItem {
                id: 1,
                asset_id: img_asset_id,
                kind: MediaKind::Image,
                x: -50.0,
                y: 100.0,
                width: 640.0,
                height: 480.0,
                rotation: 0.75,
            }
        );
        assert_eq!(
            loaded.media_items()[1],
            MediaItem {
                id: 2,
                asset_id: pdf_asset_id,
                kind: MediaKind::PdfPage { page_index: 1 },
                x: 700.0,
                y: 0.0,
                width: 595.0,
                height: 842.0,
                rotation: 0.0,
            }
        );
        assert_eq!(
            loaded.media_items()[2],
            MediaItem {
                id: 3,
                asset_id: pdf_asset_id,
                kind: MediaKind::PdfPage { page_index: 2 },
                x: 700.0,
                y: 862.0,
                width: 595.0,
                height: 842.0,
                rotation: 0.0,
            }
        );

        cleanup_sqlite_files(&path);
    }

    #[test]
    fn test_load_legacy_media_without_rotation_and_resave() {
        let path = temp_board_path("legacy_media_no_rotation");
        cleanup_sqlite_files(&path);

        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "
                CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
                CREATE TABLE strokes (
                    id INTEGER PRIMARY KEY,
                    base_width REAL NOT NULL,
                    color_r REAL NOT NULL,
                    color_g REAL NOT NULL,
                    color_b REAL NOT NULL,
                    min_x REAL NOT NULL,
                    min_y REAL NOT NULL,
                    max_x REAL NOT NULL,
                    max_y REAL NOT NULL,
                    points BLOB NOT NULL
                );
                CREATE TABLE media_assets (
                    id INTEGER PRIMARY KEY,
                    mime TEXT NOT NULL,
                    data BLOB NOT NULL
                );
                CREATE TABLE media_items (
                    id INTEGER PRIMARY KEY,
                    asset_id INTEGER NOT NULL,
                    kind TEXT NOT NULL,
                    page_index INTEGER NOT NULL,
                    x REAL NOT NULL,
                    y REAL NOT NULL,
                    width REAL NOT NULL,
                    height REAL NOT NULL
                );
                INSERT INTO meta (key, value) VALUES ('schema_version', '1');
                INSERT INTO media_assets (id, mime, data) VALUES (1, 'image/png', X'89504E47');
                INSERT INTO media_items (id, asset_id, kind, page_index, x, y, width, height)
                    VALUES (1, 1, 'image', 0, 12.0, 34.0, 200.0, 100.0);
                ",
            )
            .unwrap();
        }

        let mut loaded =
            load_board(&path).expect("legacy board with media_items without rotation should load");
        assert_eq!(loaded.media_items().len(), 1);
        assert_eq!(loaded.media_items()[0].rotation, 0.0);

        // Rotate and re-save: should ALTER TABLE and persist rotation cleanly
        loaded.media_item_mut(1).unwrap().rotation = 1.25;
        save_board(&path, &loaded).expect("resaving migrated board should succeed");

        let reloaded = load_board(&path).expect("reloaded migrated board should load");
        assert_eq!(reloaded.media_items().len(), 1);
        assert_eq!(reloaded.media_items()[0].rotation, 1.25);

        cleanup_sqlite_files(&path);
    }

    #[test]
    fn test_load_legacy_without_media_tables() {
        let path = temp_board_path("legacy_no_media");
        cleanup_sqlite_files(&path);

        // Create a legacy v1 SQLite database containing only `meta` and `strokes`
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "
                CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
                CREATE TABLE strokes (
                    id INTEGER PRIMARY KEY,
                    base_width REAL NOT NULL,
                    color_r REAL NOT NULL,
                    color_g REAL NOT NULL,
                    color_b REAL NOT NULL,
                    min_x REAL NOT NULL,
                    min_y REAL NOT NULL,
                    max_x REAL NOT NULL,
                    max_y REAL NOT NULL,
                    points BLOB NOT NULL
                );
                INSERT INTO meta (key, value) VALUES ('schema_version', '1');
                INSERT INTO meta (key, value) VALUES ('camera_x', '10');
                INSERT INTO meta (key, value) VALUES ('camera_y', '20');
                INSERT INTO meta (key, value) VALUES ('camera_zoom', '2');
                ",
            )
            .unwrap();
        }

        let loaded = load_board(&path).expect("legacy board without media tables should load");
        assert_eq!(loaded.camera.center, WorldPoint::new(10.0, 20.0));
        assert_eq!(loaded.camera.zoom, 2.0);
        assert_eq!(loaded.stroke_count(), 0);
        assert!(loaded.media_assets().is_empty());
        assert!(loaded.media_items().is_empty());

        cleanup_sqlite_files(&path);
    }

    #[test]
    fn test_save_camera_only_preserves_strokes_and_updates_camera() {
        let path = temp_board_path("save_camera_only");
        cleanup_sqlite_files(&path);

        let missing_res = save_camera_only(&path, &Camera::default());
        assert!(missing_res.is_err());

        let mut state = CanvasState::new();
        state.camera = Camera::new(WorldPoint::new(10.0, 20.0), 1.0);
        state.begin_stroke_colored(5.0, StrokeColor::GREEN, WorldPoint::new(100.0, -50.0), 0.4);
        state.append_point(WorldPoint::new(220.0, 75.0), 0.8);
        state.end_stroke();

        save_board(&path, &state).expect("initial save_board should succeed");

        let updated_camera = Camera::new(WorldPoint::new(-432.5, 987.25), 3.75);
        save_camera_only(&path, &updated_camera).expect("save_camera_only should succeed");

        let loaded = load_board(&path).expect("load_board after save_camera_only should succeed");
        assert_eq!(loaded.camera.center, updated_camera.center);
        assert_eq!(loaded.camera.zoom, updated_camera.zoom);
        assert_eq!(loaded.stroke_count(), 1);
        let stroke = loaded.strokes_iter().next().unwrap();
        assert_eq!(stroke.color, StrokeColor::GREEN);
        assert_eq!(stroke.points.len(), 2);
        assert_eq!(stroke.points[0].pos, WorldPoint::new(100.0, -50.0));
        assert_eq!(stroke.points[1].pos, WorldPoint::new(220.0, 75.0));

        cleanup_sqlite_files(&path);
    }

    #[test]
    fn test_persistent_undo_redo_across_save_and_load() {
        let path = temp_board_path("persistent_undo_redo");
        cleanup_sqlite_files(&path);

        let mut state = CanvasState::new();
        state.begin_stroke_colored(4.0, StrokeColor::BLUE, WorldPoint::new(0.0, 0.0), 0.5);
        state.append_point(WorldPoint::new(25.0, 30.0), 0.8);
        let stroke1 = state.end_stroke_returning().unwrap();

        let png_bytes = vec![0x89, 0x50, 0x4E, 0x47, 1, 2, 3, 4];
        let asset_id = state.add_media_asset("image/png".to_string(), png_bytes.clone());
        let item_ids = state.add_media_items_with_undo(vec![(
            asset_id,
            MediaKind::Image,
            100.0,
            200.0,
            320.0,
            240.0,
        )]);
        assert_eq!(item_ids.len(), 1);

        // 1x Undo: removes the media item, moving it onto redo_stack
        assert!(state.undo());
        assert_eq!(state.stroke_count(), 1);
        assert!(state.media_items().is_empty());
        assert!(state.can_undo());
        assert!(state.can_redo());

        save_board(&path, &state).expect("save_board with history should succeed");
        let mut loaded = load_board(&path).expect("load_board with history should succeed");

        assert!(loaded.can_undo());
        assert!(loaded.can_redo());
        assert_eq!(loaded.stroke_count(), 1);
        assert!(loaded.media_items().is_empty());
        // Media asset referenced only by redo_stack must still be persisted and loaded
        let loaded_asset = loaded
            .media_asset(asset_id)
            .expect("media asset from redo_stack should be persisted");
        assert_eq!(loaded_asset.data, png_bytes);

        // Redo restores the media item cleanly
        assert!(loaded.redo());
        assert!(!loaded.can_redo());
        assert_eq!(loaded.media_items().len(), 1);
        assert_eq!(loaded.media_items()[0].id, item_ids[0]);
        assert_eq!(loaded.media_items()[0].asset_id, asset_id);

        // Undo twice reverts the media item and then the stroke
        assert!(loaded.undo());
        assert!(loaded.media_items().is_empty());
        assert_eq!(loaded.stroke_count(), 1);

        assert!(loaded.undo());
        assert!(!loaded.can_undo());
        assert_eq!(loaded.stroke_count(), 0);

        // Redo brings stroke 1 back with its original ID and color
        assert!(loaded.redo());
        assert_eq!(loaded.stroke_count(), 1);
        let restored_stroke = loaded.stroke_by_id(stroke1.id).unwrap();
        assert_eq!(restored_stroke.color, StrokeColor::BLUE);

        cleanup_sqlite_files(&path);
    }

    #[test]
    fn test_save_and_load_with_high_bit_peer_ids() {
        let path = temp_board_path("high_bit_peer_ids");
        cleanup_sqlite_files(&path);

        let mut state = CanvasState::new();
        // High bit (bit 31) set -> shifted left 32 bits exceeds i64::MAX
        state.set_peer_id_prefix(0xABCD_EF01);

        state.begin_stroke_colored(3.0, StrokeColor::RED, WorldPoint::new(1.0, 2.0), 0.7);
        state.append_point(WorldPoint::new(10.0, 20.0), 0.8);
        let stroke = state.end_stroke_returning().expect("stroke expected");
        assert!(stroke.id > i64::MAX as u64);

        let asset_id = state.add_media_asset("image/png".to_string(), vec![1, 2, 3, 4]);
        assert!(asset_id > i64::MAX as u64);
        let item_ids = state.add_media_items_with_undo(vec![(
            asset_id,
            MediaKind::Image,
            5.0,
            6.0,
            100.0,
            80.0,
        )]);
        assert_eq!(item_ids.len(), 1);
        assert!(item_ids[0] > i64::MAX as u64);

        save_board(&path, &state).expect("save_board with high-bit peer IDs should succeed");
        let loaded = load_board(&path).expect("load_board with high-bit peer IDs should succeed");

        assert_eq!(loaded.stroke_count(), 1);
        assert!(loaded.stroke_by_id(stroke.id).is_some());
        assert_eq!(loaded.media_assets().len(), 1);
        assert_eq!(loaded.media_assets()[0].id, asset_id);
        assert_eq!(loaded.media_items().len(), 1);
        assert_eq!(loaded.media_items()[0].id, item_ids[0]);
        assert_eq!(loaded.media_items()[0].asset_id, asset_id);

        cleanup_sqlite_files(&path);
    }
}
