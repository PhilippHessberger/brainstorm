use crate::{BBox, Camera, CanvasState, Stroke, StrokeColor, WorldPoint};
use rusqlite::{params, Connection, OptionalExtension};
use std::path::Path;

const SCHEMA_VERSION: &str = "1";
const POINT_BYTES: usize = 20;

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

    let cam_x = state.camera.center.x.to_string();
    let cam_y = state.camera.center.y.to_string();
    let cam_zoom = state.camera.zoom.to_string();

    {
        let mut meta_stmt = tx
            .prepare_cached("INSERT OR REPLACE INTO meta (key, value) VALUES (?1, ?2)")
            .map_err(|e| format!("Meta-Statement fehlgeschlagen: {e}"))?;

        for (key, value) in [
            ("schema_version", SCHEMA_VERSION),
            ("camera_x", cam_x.as_str()),
            ("camera_y", cam_y.as_str()),
            ("camera_zoom", cam_zoom.as_str()),
        ] {
            meta_stmt
                .execute(params![key, value])
                .map_err(|e| format!("Meta-Schreiben für '{key}' fehlgeschlagen: {e}"))?;
        }
    }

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
            let id_i64 = i64::try_from(stroke.id)
                .map_err(|_| format!("Strich-ID {} überschreitet i64-Bereich", stroke.id))?;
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

    tx.commit()
        .map_err(|e| format!("Commit der Speicher-Transaktion fehlgeschlagen: {e}"))?;

    Ok(())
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
        let id = u64::try_from(id_i64)
            .map_err(|_| format!("Negative Strich-ID in Datenbank: {id_i64}"))?;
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

    Ok(CanvasState::from_loaded(loaded_strokes, camera))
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
}
