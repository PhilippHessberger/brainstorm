use std::io::{Read, Write};
use std::process::{Command, Stdio};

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

pub fn inspect_pdf(pdf_bytes: &[u8]) -> Result<PdfInfo, String> {
    let mut child = Command::new("pdfinfo")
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

    let mut child = Command::new("pdftoppm")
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
    } else if screen_w <= 2048.0 {
        2048
    } else {
        3072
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
        assert_eq!(target_pdf_width_bucket(2048.1), 3072);
        assert_eq!(target_pdf_width_bucket(5000.0), 3072);
    }
}
