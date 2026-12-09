//! Capture à la demande : duplication DXGI (spike-io, GO p50 15,1 ms), rognage
//! fenêtre/région, resize ≤ maxWidth (JAMAIS d'upscale — corromprait le repère de
//! coordonnées), JPEG q75. Pixels RAM uniquement — jamais loggés.
use anyhow::{bail, Context, Result};
use base64::Engine as _;
use spike_io::capture_dxgi::{self, DesktopDup, OutputInfo};
use std::time::Duration;

use super::frames::Rect;

pub struct CaptureResult {
    pub jpeg: Vec<u8>,
    pub base64: String,
    /// Dimensions de l'image émise.
    pub width: u32,
    pub height: u32,
    /// Rectangle physique couvert (repère bureau virtuel).
    pub bounds: Rect,
}

/// Borne dure de la référence : 2000 px sur les 2 axes, jamais d'upscale.
pub const HARD_MAX_PX: u32 = 2000;
pub const DEFAULT_MAX_WIDTH: u32 = 1280;

pub fn list_outputs() -> Result<Vec<OutputInfo>> {
    capture_dxgi::list_outputs().context("listage des sorties DXGI")
}

/// Capture une sortie (physique), optionnellement rognée (coords locales sortie),
/// puis resize ≤ max_width et encode JPEG q75.
pub fn capture_output(
    output_index: u32,
    region: Option<(u32, u32, u32, u32)>,
    max_width: u32,
    nudge: Option<&super::nudge::Nudge>,
) -> Result<CaptureResult> {
    let outputs = list_outputs()?;
    let out = outputs
        .iter()
        .find(|o| o.output_index == output_index && o.attached)
        .with_context(|| format!("sortie {output_index} attachée introuvable"))?;
    let max_width = max_width.clamp(16, HARD_MAX_PX);

    // Écran statique → DWM ne présente rien → AcquireNextFrame time out
    // (vérifié 09/12/2026). Correctif spike-io : basculer le nudge sur la sortie
    // cible avant chaque tentative → present garanti (~8-16 ms, vsync 60 Hz).
    let kick = || {
        if let Some(n) = nudge {
            n.kick(out.left + 8, out.top + 8);
        }
    };
    kick();
    let mut dup = DesktopDup::new(output_index).context("DesktopDup::new")?;
    let mut tries = 0;
    let info = loop {
        match dup.acquire(2000) {
            Ok(i) if i.LastPresentTime != 0 => break i,
            Ok(_) => {
                // Frame vide (LastPresentTime == 0) se copie en NOIR : release_frame
                // est OBLIGATOIRE avant le prochain acquire (sinon INVALID_CALL —
                // piège vérifié 09/12/2026), puis re-kick du nudge.
                tries += 1;
                if tries > 10 {
                    bail!("aucune frame DXGI récente sur la sortie {output_index}");
                }
                dup.release_frame().ok();
                std::thread::sleep(Duration::from_millis(20));
                kick();
            }
            Err(e) => {
                // Timeout / ACCESS_LOST : recréer la duplication et réessayer.
                tries += 1;
                if tries > 4 {
                    return Err(anyhow::anyhow!(
                        "DXGI : {tries} tentatives acquire échouées{} (dernière : {e:#})",
                        hr(&e)
                    ));
                }
                drop(dup);
                kick();
                dup = DesktopDup::new(output_index).context("DesktopDup::new (retry)")?;
            }
        }
    };
    dup.copy_region(region).context("copy_region")?;
    let bgra = dup.read_staging(region).context("read_staging")?;
    dup.release_frame().ok();

    let (dx, dy, w, h) = region.unwrap_or((0, 0, out.width, out.height));
    // bounds physiques (l'origine de la sortie peut être négative)
    let bounds = Rect {
        x: out.left + dx as i32,
        y: out.top + dy as i32,
        w: w as i32,
        h: h as i32,
    };

    // BGRA → Rgba (échange R/B), resize si trop large (jamais d'upscale)
    let mut rgba: Vec<u8> = Vec::with_capacity(bgra.len());
    for px in bgra.chunks_exact(4) {
        rgba.push(px[2]); // R
        rgba.push(px[1]); // G
        rgba.push(px[0]); // B
        rgba.push(px[3]); // A
    }
    let mut img = image::RgbaImage::from_raw(w, h, rgba)
        .context("from_raw (dimensions incohérentes)")?;
    if w > max_width {
        let new_h = ((h as f64) * (max_width as f64) / (w as f64)).round().max(1.0) as u32;
        img = image::imageops::resize(&img, max_width, new_h, image::imageops::FilterType::Triangle);
    }
    let (ew, eh) = (img.width(), img.height());

    let mut jpeg: Vec<u8> = Vec::new();
    {
        let mut cursor = std::io::Cursor::new(&mut jpeg);
        let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut cursor, 75);
        enc.encode_image(&image::DynamicImage::ImageRgba8(img))
            .context("encode JPEG")?;
    }
    let b64 = base64::engine::general_purpose::STANDARD.encode(&jpeg);

    Ok(CaptureResult {
        jpeg,
        base64: b64,
        width: ew,
        height: eh,
        bounds,
    })
}

/// Choisit la sortie contenant un point physique (ou la première attachée).
pub fn output_containing(x: i32, y: i32) -> Result<u32> {
    let outputs = list_outputs()?;
    for o in outputs.iter().filter(|o| o.attached) {
        if x >= o.left && x < o.right && y >= o.top && y < o.bottom {
            return Ok(o.output_index);
        }
    }
    // point hors de tout écran → sortie « primaire » (celle contenant (0,0)) ou la première
    outputs
        .iter()
        .find(|o| o.attached && o.left <= 0 && o.top <= 0 && o.right > 0 && o.bottom > 0)
        .or_else(|| outputs.iter().find(|o| o.attached))
        .map(|o| o.output_index)
        .context("aucune sortie attachée")
}

/// HRESULT du premier windows::core::Error dans la chaîne (diagnostic DXGI).
fn hr(e: &anyhow::Error) -> String {
    use anyhow::Chain as _;
    e.chain()
        .filter_map(|c| c.downcast_ref::<windows::core::Error>())
        .next()
        .map(|w| format!(" HRESULT=0x{:08X}", w.code().0 as u32))
        .unwrap_or_default()
}
