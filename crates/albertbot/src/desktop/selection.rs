//! Sélection du contrôle actif via UI Automation. Ni frappe ni presse-papiers.

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationTextPattern,
    UIA_TextPatternId,
};
use windows::Win32::UI::WindowsAndMessaging::{GetAncestor, GetForegroundWindow, GA_ROOT};

const MAX_CHARS: usize = 4000;

struct ComGuard(bool);
impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

/// Blocking: call from `spawn_blocking`.
pub(crate) fn selected_text(hwnd: i64) -> Option<String> {
    let target = HWND(hwnd as *mut core::ffi::c_void);
    if target.is_invalid() {
        return None;
    }
    let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let _com = ComGuard(crate::sysaudio::must_uninitialize(hr).ok()?);
    let text = read(target).ok().flatten()?;
    // Focus may have moved while reading.
    (unsafe { GetForegroundWindow() } == target).then_some(text)
}

fn read(target: HWND) -> windows::core::Result<Option<String>> {
    unsafe {
        if GetForegroundWindow() != target {
            return Ok(None);
        }
        let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
        let el = uia.GetFocusedElement()?;
        if el.CurrentIsPassword()?.as_bool()
            || el.CurrentIsOffscreen()?.as_bool()
            || owner_root(&uia, &el)? != Some(target)
        {
            return Ok(None);
        }
        let pattern: IUIAutomationTextPattern = el.GetCurrentPatternAs(UIA_TextPatternId)?;
        let ranges = pattern.GetSelection()?;
        if ranges.Length()? != 1 {
            return Ok(None); // none or multiple: uncertain
        }
        // 4000 chars need at most 8000 UTF-16 units; one more unit means too long.
        let limit = (MAX_CHARS * 2 + 1) as i32;
        let raw = ranges.GetElement(0)?.GetText(limit)?;
        if raw.len() >= limit as usize {
            return Ok(None);
        }
        let text = raw.to_string();
        let n = text.chars().count();
        Ok((n > 0 && n <= MAX_CHARS && !text.trim().is_empty()).then_some(text))
    }
}

/// Top-level window owning `el`: first ancestor with a native HWND, then GA_ROOT.
fn owner_root(
    uia: &IUIAutomation,
    el: &IUIAutomationElement,
) -> windows::core::Result<Option<HWND>> {
    unsafe {
        let walker = uia.ControlViewWalker()?;
        let mut cur = el.clone();
        for _ in 0..64 {
            let h = cur.CurrentNativeWindowHandle()?;
            if !h.is_invalid() {
                let root = GetAncestor(h, GA_ROOT);
                return Ok((!root.is_invalid()).then_some(root));
            }
            match walker.GetParentElement(&cur) {
                Ok(p) => cur = p,
                Err(_) => return Ok(None),
            }
        }
        Ok(None)
    }
}
