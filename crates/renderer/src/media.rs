use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::{mpsc, Arc, Mutex};

#[derive(Debug, Clone)]
pub struct DecodedImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PdfInfo {
    pub page_count: u32,
    pub page_width_pts: f64,
    pub page_height_pts: f64,
}

pub fn decode_image_bytes(bytes: &[u8]) -> Result<DecodedImage, String> {
    let img = image::load_from_memory(bytes)
        .map_err(|e| format!("Bild-Dekodierung fehlgeschlagen: {e}"))?;
    let rgba = img.to_rgba8();
    let width = rgba.width();
    let height = rgba.height();
    Ok(DecodedImage {
        width,
        height,
        rgba: rgba.into_raw(),
    })
}

fn poppler_command(tool: &str) -> Command {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;

        let exe_name = format!("{tool}.exe");
        let resolved = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|dir| dir.join(&exe_name)))
            .filter(|candidate| candidate.is_file());

        let mut cmd = match resolved {
            Some(path) => Command::new(path),
            None => Command::new(tool),
        };
        cmd.creation_flags(CREATE_NO_WINDOW);
        cmd
    }
    #[cfg(not(target_os = "windows"))]
    {
        Command::new(tool)
    }
}

pub fn inspect_pdf(pdf_bytes: &[u8]) -> Result<PdfInfo, String> {
    let mut child = poppler_command("pdfinfo")
        .arg("-")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("pdfinfo konnte nicht gestartet werden: {e}"))?;

    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| "pdfinfo stdin fehlt".to_string())?;
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| "pdfinfo stdout fehlt".to_string())?;
    let mut stderr = child
        .stderr
        .take()
        .ok_or_else(|| "pdfinfo stderr fehlt".to_string())?;

    let (write_res, out_res, err_res) = std::thread::scope(|s| {
        let writer = s.spawn(move || {
            let res = stdin.write_all(pdf_bytes);
            drop(stdin);
            res
        });

        let err_reader = s.spawn(move || {
            let mut buf = Vec::new();
            let res = stderr.read_to_end(&mut buf);
            res.map(|_| buf)
        });

        let mut out_buf = Vec::new();
        let out_res = stdout.read_to_end(&mut out_buf).map(|_| out_buf);

        let write_res = writer
            .join()
            .unwrap_or_else(|_| Err(std::io::Error::other("pdfinfo writer thread panicked")));
        let err_res = err_reader
            .join()
            .unwrap_or_else(|_| Err(std::io::Error::other("pdfinfo stderr thread panicked")));

        (write_res, out_res, err_res)
    });

    let status = child
        .wait()
        .map_err(|e| format!("Warten auf pdfinfo fehlgeschlagen: {e}"))?;

    let stderr_bytes = err_res.unwrap_or_default();
    if !status.success() {
        let stderr_msg = String::from_utf8_lossy(&stderr_bytes);
        return Err(format!(
            "pdfinfo fehlgeschlagen ({status}): {}",
            stderr_msg.trim()
        ));
    }

    if let Err(e) = write_res {
        if e.kind() != std::io::ErrorKind::BrokenPipe {
            return Err(format!("Schreiben an pdfinfo fehlgeschlagen: {e}"));
        }
    }

    let stdout_bytes =
        out_res.map_err(|e| format!("Lesen von pdfinfo stdout fehlgeschlagen: {e}"))?;
    let stdout_str = String::from_utf8_lossy(&stdout_bytes);

    let mut page_count: u32 = 1;
    let mut page_width_pts: f64 = 595.0;
    let mut page_height_pts: f64 = 842.0;

    for line in stdout_str.lines() {
        if let Some(rest) = line.strip_prefix("Pages:") {
            if let Ok(n) = rest.trim().parse::<u32>() {
                page_count = n.max(1);
            }
        } else if let Some(rest) = line.strip_prefix("Page size:") {
            if let Some((w_part, h_rest)) = rest.split_once('x') {
                let w_str = w_part.trim();
                let h_str = h_rest.split_whitespace().next().unwrap_or("");
                if let (Ok(w), Ok(h)) = (w_str.parse::<f64>(), h_str.parse::<f64>()) {
                    if w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0 {
                        page_width_pts = w;
                        page_height_pts = h;
                    }
                }
            }
        }
    }

    Ok(PdfInfo {
        page_count,
        page_width_pts,
        page_height_pts,
    })
}

pub fn render_pdf_page_rgba(
    pdf_bytes: &[u8],
    page_index_1based: u32,
    target_px_width: u32,
) -> Result<DecodedImage, String> {
    let p = page_index_1based.max(1).to_string();
    let w = target_px_width.max(1).to_string();

    let mut child = poppler_command("pdftoppm")
        .args([
            "-png",
            "-f",
            &p,
            "-l",
            &p,
            "-scale-to-x",
            &w,
            "-scale-to-y",
            "-1",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("pdftoppm konnte nicht gestartet werden: {e}"))?;

    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| "pdftoppm stdin fehlt".to_string())?;
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| "pdftoppm stdout fehlt".to_string())?;
    let mut stderr = child
        .stderr
        .take()
        .ok_or_else(|| "pdftoppm stderr fehlt".to_string())?;

    let (write_res, out_res, err_res) = std::thread::scope(|s| {
        let writer = s.spawn(move || {
            let res = stdin.write_all(pdf_bytes);
            drop(stdin);
            res
        });

        let err_reader = s.spawn(move || {
            let mut buf = Vec::new();
            let res = stderr.read_to_end(&mut buf);
            res.map(|_| buf)
        });

        let mut png_buf = Vec::new();
        let out_res = stdout.read_to_end(&mut png_buf).map(|_| png_buf);

        let write_res = writer
            .join()
            .unwrap_or_else(|_| Err(std::io::Error::other("pdftoppm writer thread panicked")));
        let err_res = err_reader
            .join()
            .unwrap_or_else(|_| Err(std::io::Error::other("pdftoppm stderr thread panicked")));

        (write_res, out_res, err_res)
    });

    let status = child
        .wait()
        .map_err(|e| format!("Warten auf pdftoppm fehlgeschlagen: {e}"))?;

    let stderr_bytes = err_res.unwrap_or_default();
    if !status.success() {
        let stderr_msg = String::from_utf8_lossy(&stderr_bytes);
        return Err(format!(
            "pdftoppm fehlgeschlagen ({status}): {}",
            stderr_msg.trim()
        ));
    }

    if let Err(e) = write_res {
        if e.kind() != std::io::ErrorKind::BrokenPipe {
            return Err(format!("Schreiben an pdftoppm fehlgeschlagen: {e}"));
        }
    }

    let png_bytes =
        out_res.map_err(|e| format!("Lesen von pdftoppm stdout fehlgeschlagen: {e}"))?;
    decode_image_bytes(&png_bytes)
}

pub fn target_pdf_width_bucket(screen_w: f64) -> u32 {
    if screen_w <= 512.0 {
        512
    } else if screen_w <= 1024.0 {
        1024
    } else {
        2048
    }
}

#[derive(Debug, Clone)]
pub struct PdfResult {
    pub asset_id: u64,
    pub page_index: u32,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl PdfResult {
    pub fn into_decoded_image(self) -> DecodedImage {
        DecodedImage {
            width: self.width,
            height: self.height,
            rgba: self.rgba,
        }
    }
}

struct PdfJob {
    generation: u64,
    asset_id: u64,
    page_index: u32,
    target_width: u32,
    pdf_bytes: Arc<Vec<u8>>,
}

#[derive(Default)]
struct WorkerShared {
    generation: u64,
    in_flight: HashSet<(u64, u32, u32)>,
    failed: HashSet<(u64, u32, u32)>,
    asset_cache: HashMap<u64, Arc<Vec<u8>>>,
}

pub struct PdfRenderWorker {
    job_tx: Option<mpsc::Sender<PdfJob>>,
    result_rx: Mutex<mpsc::Receiver<PdfResult>>,
    shared: Arc<Mutex<WorkerShared>>,
    worker_thread: Option<std::thread::JoinHandle<()>>,
}

impl Default for PdfRenderWorker {
    fn default() -> Self {
        Self::new()
    }
}

impl PdfRenderWorker {
    pub fn new() -> Self {
        let (job_tx, job_rx) = mpsc::channel::<PdfJob>();
        let (result_tx, result_rx) = mpsc::channel::<PdfResult>();
        let shared = Arc::new(Mutex::new(WorkerShared::default()));
        let shared_worker = Arc::clone(&shared);

        let handle = std::thread::Builder::new()
            .name("pdf-render-worker".to_string())
            .spawn(move || {
                while let Ok(job) = job_rx.recv() {
                    let is_stale = {
                        let guard = shared_worker.lock().unwrap_or_else(|e| e.into_inner());
                        guard.generation != job.generation
                    };
                    if is_stale {
                        continue;
                    }

                    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        render_pdf_page_rgba(&job.pdf_bytes, job.page_index, job.target_width)
                    }));

                    let key = (job.asset_id, job.page_index, job.target_width);
                    let send_payload = {
                        let mut guard = shared_worker.lock().unwrap_or_else(|e| e.into_inner());
                        if guard.generation != job.generation {
                            None
                        } else {
                            guard.in_flight.remove(&key);
                            match res {
                                Ok(Ok(decoded)) => Some(PdfResult {
                                    asset_id: job.asset_id,
                                    page_index: job.page_index,
                                    width: decoded.width,
                                    height: decoded.height,
                                    rgba: decoded.rgba,
                                }),
                                Ok(Err(_)) | Err(_) => {
                                    guard.failed.insert(key);
                                    None
                                }
                            }
                        }
                    };

                    if let Some(payload) = send_payload {
                        if result_tx.send(payload).is_err() {
                            break;
                        }
                    }
                }
            })
            .ok();

        let job_tx = if handle.is_some() { Some(job_tx) } else { None };
        Self {
            job_tx,
            result_rx: Mutex::new(result_rx),
            shared,
            worker_thread: handle,
        }
    }

    pub fn request_page(
        &self,
        asset_id: u64,
        page_index: u32,
        target_width: u32,
        pdf_bytes: &[u8],
    ) {
        let Some(tx) = &self.job_tx else {
            return;
        };
        let key = (asset_id, page_index, target_width);
        let (generation, shared_bytes) = {
            let mut guard = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            if guard.in_flight.contains(&key) || guard.failed.contains(&key) {
                return;
            }
            guard.in_flight.insert(key);

            let needs_insert = match guard.asset_cache.get(&asset_id) {
                Some(existing) => existing.len() != pdf_bytes.len(),
                None => true,
            };
            if needs_insert {
                guard
                    .asset_cache
                    .insert(asset_id, Arc::new(pdf_bytes.to_vec()));
            }
            let Some(bytes_arc) = guard.asset_cache.get(&asset_id).map(Arc::clone) else {
                guard.in_flight.remove(&key);
                return;
            };
            (guard.generation, bytes_arc)
        };

        let job = PdfJob {
            generation,
            asset_id,
            page_index,
            target_width,
            pdf_bytes: shared_bytes,
        };
        if tx.send(job).is_err() {
            let mut guard = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            if guard.generation == generation {
                guard.in_flight.remove(&key);
            }
        }
    }

    pub fn poll_results(&self) -> Vec<PdfResult> {
        let mut results = Vec::new();
        let rx = self.result_rx.lock().unwrap_or_else(|e| e.into_inner());
        while let Ok(res) = rx.try_recv() {
            results.push(res);
        }
        results
    }

    pub fn clear_in_flight(&self) {
        {
            let mut guard = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            guard.generation = guard.generation.wrapping_add(1);
            guard.in_flight.clear();
            guard.failed.clear();
            guard.asset_cache.clear();
        }
        let rx = self.result_rx.lock().unwrap_or_else(|e| e.into_inner());
        while rx.try_recv().is_ok() {}
    }
}

impl Drop for PdfRenderWorker {
    fn drop(&mut self) {
        self.job_tx.take();
        let _ = self.worker_thread.take();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};
    use std::io::Cursor;

    #[test]
    fn test_decode_image_bytes_roundtrip() {
        let mut img = RgbaImage::new(2, 2);
        img.put_pixel(0, 0, Rgba([255, 0, 0, 255]));
        img.put_pixel(1, 0, Rgba([0, 255, 0, 255]));
        img.put_pixel(0, 1, Rgba([0, 0, 255, 255]));
        img.put_pixel(1, 1, Rgba([10, 20, 30, 128]));

        let mut png_bytes = Vec::new();
        DynamicImage::ImageRgba8(img)
            .write_to(&mut Cursor::new(&mut png_bytes), ImageFormat::Png)
            .expect("encoding 2x2 png in memory should succeed");

        let decoded = decode_image_bytes(&png_bytes).expect("decoding 2x2 png should succeed");
        assert_eq!(decoded.width, 2);
        assert_eq!(decoded.height, 2);
        assert_eq!(
            decoded.rgba,
            vec![
                255, 0, 0, 255, // (0, 0)
                0, 255, 0, 255, // (1, 0)
                0, 0, 255, 255, // (0, 1)
                10, 20, 30, 128, // (1, 1)
            ]
        );

        assert!(decode_image_bytes(b"not an image").is_err());
    }

    #[test]
    fn test_target_pdf_width_bucket() {
        assert_eq!(target_pdf_width_bucket(0.0), 512);
        assert_eq!(target_pdf_width_bucket(256.0), 512);
        assert_eq!(target_pdf_width_bucket(512.0), 512);
        assert_eq!(target_pdf_width_bucket(512.1), 1024);
        assert_eq!(target_pdf_width_bucket(1024.0), 1024);
        assert_eq!(target_pdf_width_bucket(1024.1), 2048);
        assert_eq!(target_pdf_width_bucket(2048.0), 2048);
        assert_eq!(target_pdf_width_bucket(2048.1), 2048);
        assert_eq!(target_pdf_width_bucket(5000.0), 2048);
    }

    #[test]
    fn test_pdf_worker_dedup_and_clear_in_flight() {
        let worker = PdfRenderWorker::new();
        assert!(worker.poll_results().is_empty());

        // Request an invalid PDF twice; should deduplicate and never panic
        worker.request_page(1, 1, 512, b"not-a-pdf");
        worker.request_page(1, 1, 512, b"not-a-pdf");

        // Wait briefly for worker thread to process the invalid job
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert!(worker.poll_results().is_empty());

        // Clear in-flight and asset cache on simulated board switch
        worker.clear_in_flight();
        assert!(worker.poll_results().is_empty());
    }
}
