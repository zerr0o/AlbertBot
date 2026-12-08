//! Capture a la demande via DXGI Desktop Duplication (par moniteur physique).
//!
//! Pourquoi DXGI : les fenetres NOREDIRECTIONBITMAP (gpui, certains Electron /
//! DirectComposition) sont invisibles pour BitBlt / GetWindowDC. La duplication
//! lit l'image finale composee par DWM : elle voit tout.
//!
//! Pieges connus (details dans REPORT.md) :
//! - La duplication est PAR SORTIE physique (IDXGIOutput), pas par bureau
//!   virtuel : une duplication par moniteur a capturer. Les coordinates de
//!   `DesktopCoordinates` sont physiques (repere du bureau virtuel, origine
//!   possible negative).
//! - `Access lost` (changement de mode, reset pilote, verrouillage session) :
//!   AcquireNextFrame renvoie DXGI_ERROR_ACCESS_LOST -> refaire DuplicateOutput.
//! - La texture acquise vit sur le GPU : copie vers un staging CPU + Map
//!   obligatoire pour lire les pixels.
//! - Awareness DPI per-monitor a regler au demarrage du processus, sinon
//!   tailles logiques et physiques divergent.
//! - Le curseur et le HUD WDA_EXCLUDEFROMCAPTURE n'apparaissent pas dans la
//!   frame (le HUD spike-gpui est donc jamais capture par DXGI).

use anyhow::{Context, Result, bail};
use windows::core::Interface as _;
use windows::Win32::Foundation::{HMODULE, RECT};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};

/// Description d'une sortie (moniteur) enumerée via l'adaptateur du device.
#[derive(Debug, Clone)]
pub struct OutputInfo {
    pub output_index: u32,
    pub device_name: String,
    /// Rectangle physique dans le repere du bureau virtuel (peut etre negatif).
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
    pub width: u32,
    pub height: u32,
    pub attached: bool,
}

/// Enumere les sorties de l'adaptateur rattache au device D3D11 hardware.
pub fn list_outputs() -> Result<Vec<OutputInfo>> {
    let (device, _context) = create_device_with_context()?;
    let dxgi_device: IDXGIDevice = unsafe { device.cast() }.context("cast IDXGIDevice")?;
    let adapter: IDXGIAdapter = unsafe { dxgi_device.GetParent() }.context("GetParent adapter")?;

    let mut outputs = Vec::new();
    let mut i = 0u32;
    while let Ok(output) = unsafe { adapter.EnumOutputs(i) } {
        let desc = unsafe { output.GetDesc() }.context("IDXGIOutput::GetDesc")?;
        let name: String = desc
            .DeviceName
            .iter()
            .take_while(|&&c| c != 0)
            .map(|&c| c as u8 as char)
            .collect();
        let r = desc.DesktopCoordinates;
        outputs.push(OutputInfo {
            output_index: i,
            device_name: name,
            left: r.left,
            top: r.top,
            right: r.right,
            bottom: r.bottom,
            width: (r.right - r.left) as u32,
            height: (r.bottom - r.top) as u32,
            attached: desc.AttachedToDesktop.as_bool(),
        });
        i += 1;
    }
    Ok(outputs)
}

fn create_device_with_context() -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    let mut device: Option<ID3D11Device> = None;
    let mut context: Option<ID3D11DeviceContext> = None;
    unsafe {
        D3D11CreateDevice(
            None::<&IDXGIAdapter>,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_FLAG(0),
            None,
            7, // D3D11_SDK_VERSION
            Some(&mut device),
            None,
            Some(&mut context),
        )
        .context("D3D11CreateDevice")?;
    }
    let device = device.context("aucun device D3D11 cree")?;
    let context = context.context("aucun contexte D3D11 cree")?;
    Ok((device, context))
}

/// Duplication DXGI pour UN moniteur : acquire -> copie region -> lecture CPU.
pub struct DesktopDup {
    duplication: IDXGIOutputDuplication,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    staging: ID3D11Texture2D,
    pub width: u32,
    pub height: u32,
    frame: Option<ID3D11Texture2D>,
}

impl DesktopDup {
    /// Ouvre la duplication pour la sortie `output_index` de l'adaptateur
    /// hardware par defaut.
    pub fn new(output_index: u32) -> Result<Self> {
        let (device, context) = create_device_with_context()?;

        let dxgi_device: IDXGIDevice = unsafe { device.cast() }.context("cast IDXGIDevice")?;
        let adapter: IDXGIAdapter = unsafe { dxgi_device.GetParent() }.context("GetParent adapter")?;
        let output = unsafe { adapter.EnumOutputs(output_index) }
            .with_context(|| format!("EnumOutputs({output_index})"))?;
        let desc = unsafe { output.GetDesc() }.context("GetDesc")?;
        if !desc.AttachedToDesktop.as_bool() {
            bail!("sortie {} non attachee au bureau", output_index);
        }
        let width = (desc.DesktopCoordinates.right - desc.DesktopCoordinates.left) as u32;
        let height = (desc.DesktopCoordinates.bottom - desc.DesktopCoordinates.top) as u32;

        let output1: IDXGIOutput1 = unsafe { output.cast() }.context("cast IDXGIOutput1")?;
        let duplication = unsafe { output1.DuplicateOutput(&device) }
            .context("DuplicateOutput (DXGI desktop duplication indisponible ?)")?;

        // Staging CPU-readable a la taille complete de la sortie.
        let tdesc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
        };
        let mut staging: Option<ID3D11Texture2D> = None;
        unsafe { device.CreateTexture2D(&tdesc, None, Some(&mut staging)) }
            .context("CreateTexture2D staging")?;
        let staging = staging.context("staging non cree")?;

        Ok(Self { duplication, device, context, staging, width, height, frame: None })
    }

    /// Attend une NOUVELLE frame presentee (timeout ms). Erreur = timeout ou
    /// access lost. Stocke la texture acquise pour `read_region`.
    pub fn acquire(&mut self, timeout_ms: u32) -> Result<DXGI_OUTDUPL_FRAME_INFO> {
        let mut info = unsafe { core::mem::zeroed::<DXGI_OUTDUPL_FRAME_INFO>() };
        let mut res: Option<IDXGIResource> = None;
        unsafe { self.duplication.AcquireNextFrame(timeout_ms, &mut info, &mut res) }
            .context("AcquireNextFrame")?;
        let res = res.context("resource de bureau absente")?;
        let tex: ID3D11Texture2D = unsafe { res.cast() }.context("cast ID3D11Texture2D")?;
        self.frame = Some(tex);
        Ok(info)
    }

    /// Copie la frame acquise (ou une region) vers le staging.
    /// `region = Some((x, y, w, h))` en pixels physiques de la sortie.
    pub fn copy_region(&mut self, region: Option<(u32, u32, u32, u32)>) -> Result<()> {
        let frame = self.frame.as_ref().context("pas de frame acquise")?;
        let (dx, dy, w, h) = region.unwrap_or((0, 0, self.width, self.height));
        if dx + w > self.width || dy + h > self.height {
            bail!("region {}x{}+{}+{} hors sortie {}x{}", w, h, dx, dy, self.width, self.height);
        }
        let src_box = D3D11_BOX {
            left: dx,
            top: dy,
            front: 0,
            right: dx + w,
            bottom: dy + h,
            back: 1,
        };
        unsafe {
            self.context.CopySubresourceRegion(
                &self.staging, 0, 0, 0, 0, frame, 0, Some(&src_box),
            );
        }
        Ok(())
    }

    /// Map le staging, copie les lignes utiles dans un Vec BGRA, unmmap.
    /// `region` doit correspondre a la derniere `copy_region`.
    pub fn read_staging(&mut self, region: Option<(u32, u32, u32, u32)>) -> Result<Vec<u8>> {
        let (_, _, w, h) = region.unwrap_or((0, 0, self.width, self.height));
        let mut mapped = unsafe { core::mem::zeroed::<D3D11_MAPPED_SUBRESOURCE>() };
        unsafe { self.context.Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)) }
            .context("Map staging")?;
        let mut out = vec![0u8; (w as usize) * 4 * (h as usize)];
        let pitch = mapped.RowPitch as usize;
        let row_bytes = (w as usize) * 4;
        let src = mapped.pData as *const u8;
        for row in 0..h as usize {
            unsafe {
                core::ptr::copy_nonoverlapping(
                    src.add(row * pitch),
                    out[row * row_bytes..].as_mut_ptr(),
                    row_bytes,
                )
            };
        }
        unsafe { self.context.Unmap(&self.staging, 0) };
        Ok(out)
    }

    /// Libere la frame courante (obligatoire avant le prochain acquire).
    pub fn release_frame(&mut self) -> Result<()> {
        self.frame = None;
        unsafe { self.duplication.ReleaseFrame() }.context("ReleaseFrame")
    }
}
