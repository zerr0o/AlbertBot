//! Bordure orange autour de chaque écran pendant que le modèle pilote
//! l'ordinateur. Même aspect que Prime Agent Studio : #FF8A24, opaque sur les
//! 2 pixels du bord, fondu quadratique jusqu'à 24 pixels vers l'intérieur.
//! Les fenêtres laissent passer les clics, ne prennent jamais le focus et sont
//! exclues des captures : le modèle ne voit pas la bordure. Sans exclusion
//! confirmée, la bordure n'est pas affichée. Pendant l'affichage, un garde
//! (`TopmostGuard`, partagé avec le HUD) la remet au-dessus si une autre
//! fenêtre passe devant.
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject, AC_SRC_ALPHA,
    AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, DIB_RGB_COLORS, HGDIOBJ,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThreadId};
use windows::Win32::UI::Shell::{QUNS_NOT_PRESENT, QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState};
use windows::Win32::UI::WindowsAndMessaging::*;

const FADE_PX: i32 = 24;
const ALPHA_MAX: f64 = 240.0;
const R: u32 = 255;
const G: u32 = 138;
const B: u32 = 36;
const WM_SHOW: u32 = WM_APP + 1;
const WM_HIDE: u32 = WM_APP + 2;
/// Lecture du premier plan pendant que la bordure est affichée.
const POLL_MS: u32 = 100;

/// Rectangle d'un écran en pixels physiques : (x, y, largeur, hauteur).
type Screen = (i32, i32, i32, i32);

/// Pixel BGRA prémultiplié à `distance` pixels du bord de l'écran.
fn border_pixel(distance: i32) -> u32 {
    if distance >= FADE_PX {
        return 0;
    }
    let alpha = if distance < 2 {
        ALPHA_MAX
    } else {
        let t = (FADE_PX - distance) as f64 / (FADE_PX - 2) as f64;
        ALPHA_MAX * t * t
    }
    .round() as u32;
    (alpha << 24) | (R * alpha / 255) << 16 | (G * alpha / 255) << 8 | (B * alpha / 255)
}

/// Les quatre bandes d'un écran, en coordonnées locales : (x, y, largeur, hauteur).
/// Quatre bandes fines plutôt qu'une fenêtre plein écran : ~1 Mo par écran au lieu de ~30.
fn strips(w: i32, h: i32) -> [(i32, i32, i32, i32); 4] {
    [
        (0, 0, w, FADE_PX),
        (0, h - FADE_PX, w, FADE_PX),
        (0, FADE_PX, FADE_PX, h - 2 * FADE_PX),
        (w - FADE_PX, FADE_PX, FADE_PX, h - 2 * FADE_PX),
    ]
}

#[cfg_attr(test, derive(Default))]
pub struct Overlay {
    thread_id: Arc<AtomicU32>,
}

impl Overlay {
    pub fn spawn() -> Self {
        let thread_id = Arc::new(AtomicU32::new(0));
        let slot = thread_id.clone();
        let _ = std::thread::Builder::new().name("overlay".into()).spawn(move || unsafe { run(slot) });
        Self { thread_id }
    }

    pub fn show(&self) {
        self.post(WM_SHOW);
    }

    pub fn hide(&self) {
        self.post(WM_HIDE);
    }

    fn post(&self, msg: u32) {
        let tid = self.thread_id.load(Ordering::Relaxed);
        if tid != 0 {
            unsafe {
                let _ = PostThreadMessageW(tid, msg, WPARAM(0), LPARAM(0));
            }
        }
    }
}

fn screens() -> Vec<Screen> {
    super::capture::list_outputs()
        .unwrap_or_default()
        .iter()
        .filter(|o| o.attached)
        .map(|o| (o.left, o.top, o.width as i32, o.height as i32))
        .collect()
}

/// Crée une bande, la peint et vérifie son exclusion des captures. `None` si
/// une étape échoue : rien n'est alors affiché.
unsafe fn create_strip(hinst: HINSTANCE, screen: Screen, strip: (i32, i32, i32, i32)) -> Option<HWND> {
    unsafe {
        let (sx, sy, sw, sh) = screen;
        let (x, y, w, h) = strip;
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            w!("AlbertBotOverlay"),
            w!(""),
            WS_POPUP,
            sx + x,
            sy + y,
            w,
            h,
            None,
            None,
            Some(hinst),
            None,
        )
        .ok()?;
        if !exclude_from_capture(hwnd) {
            let _ = DestroyWindow(hwnd);
            return None;
        }
        let screen_dc = GetDC(None);
        let mem_dc = CreateCompatibleDC(Some(screen_dc));
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // négatif : première ligne en haut
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let painted = CreateDIBSection(Some(screen_dc), &info, DIB_RGB_COLORS, &mut bits, None, 0).ok().map(|bitmap| {
            let pixels = std::slice::from_raw_parts_mut(bits as *mut u32, (w * h) as usize);
            for (i, px) in pixels.iter_mut().enumerate() {
                let (mx, my) = (x + i as i32 % w, y + i as i32 / w);
                *px = border_pixel(mx.min(my).min(sw - 1 - mx).min(sh - 1 - my));
            }
            let old = SelectObject(mem_dc, HGDIOBJ(bitmap.0));
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
                ..Default::default()
            };
            let ok = UpdateLayeredWindow(
                hwnd,
                Some(screen_dc),
                Some(&POINT { x: sx + x, y: sy + y }),
                Some(&SIZE { cx: w, cy: h }),
                Some(mem_dc),
                Some(&POINT::default()),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )
            .is_ok();
            SelectObject(mem_dc, old);
            let _ = DeleteObject(HGDIOBJ(bitmap.0));
            ok
        });
        let _ = DeleteDC(mem_dc);
        ReleaseDC(None, screen_dc);
        if painted != Some(true) {
            let _ = DestroyWindow(hwnd);
            return None;
        }
        Some(hwnd)
    }
}

// ------------------------------------------------- rang « au-dessus de tout »

/// Une fenêtre de la pile Windows, du haut vers le bas, réduite à ce qui
/// compte pour savoir si elle recouvre nos fenêtres.
#[derive(Clone, Copy, Debug)]
struct Layer {
    id: isize,
    /// Une de nos fenêtres à garder au-dessus.
    ours: bool,
    /// Visible, non réduite, susceptible de cacher la fenêtre contrôlée.
    blocks: bool,
    rect: (i32, i32, i32, i32), // gauche, haut, droite, bas
}

fn overlaps(a: (i32, i32, i32, i32), b: (i32, i32, i32, i32)) -> bool {
    a.0 < b.2 && b.0 < a.2 && a.1 < b.3 && b.1 < a.3
}

/// Première fenêtre étrangère placée au-dessus d'une de nos fenêtres et qui la
/// chevauche. `stack` va du haut vers le bas de la pile.
fn first_blocker(stack: &[Layer]) -> Option<isize> {
    stack.iter().enumerate().find_map(|(i, l)| {
        (l.blocks && stack[i + 1..].iter().any(|o| o.ours && overlaps(l.rect, o.rect))).then_some(l.id)
    })
}

/// Quand vérifier le rang. Vérification immédiate au changement de premier
/// plan, puis une seconde peu après : une fenêtre activée se remonte parfois
/// elle-même au-dessus juste après. Sinon, une vérification par période.
#[derive(Debug)]
struct Schedule {
    foreground: isize,
    next: Option<std::time::Instant>,
}

const RECHECK: std::time::Duration = std::time::Duration::from_millis(250);
const PERIOD: std::time::Duration = std::time::Duration::from_millis(700);

impl Schedule {
    /// (vérification due, premier plan changé).
    fn due(&mut self, foreground: isize, now: std::time::Instant) -> (bool, bool) {
        if foreground != self.foreground {
            self.foreground = foreground;
            self.next = Some(now + RECHECK);
            return (true, true);
        }
        match self.next {
            Some(t) if now < t => (false, false),
            _ => {
                self.next = Some(now + PERIOD);
                (true, false)
            }
        }
    }
}

/// Garde des fenêtres toujours au-dessus (HUD, bordure) : Windows et d'autres
/// applications « toujours au-dessus » peuvent passer devant elles. `poll` est
/// à appeler souvent (toutes les 30 à 100 ms) depuis le thread propriétaire
/// des fenêtres ; il ne lit que la fenêtre de premier plan, sauf quand une
/// vérification est due. Il ne montre jamais une fenêtre cachée, n'active
/// rien et ne touche pas à l'exclusion des captures.
pub(crate) struct TopmostGuard {
    schedule: Schedule,
    /// Fenêtre restée devant malgré une réassertion (bande système : menu
    /// Démarrer, Alt+Tab...). Ignorée jusqu'au prochain changement de premier plan.
    unbeatable: Option<isize>,
}

impl TopmostGuard {
    pub(crate) fn new() -> Self {
        Self { schedule: Schedule { foreground: 0, next: None }, unbeatable: None }
    }

    /// Force la prochaine vérification (fenêtres tout juste montrées).
    pub(crate) fn wake(&mut self) {
        self.schedule.next = None;
    }

    pub(crate) fn poll(&mut self, ours: &[HWND]) {
        unsafe {
            let fg = GetForegroundWindow();
            // Pas de premier plan : bureau sécurisé (UAC, verrouillage) ou
            // changement en cours. On ne touche à rien.
            if fg.is_invalid() {
                return;
            }
            let (due, fg_changed) = self.schedule.due(fg.0 as isize, std::time::Instant::now());
            if fg_changed {
                self.unbeatable = None;
            }
            if !due {
                return;
            }
            let visible: Vec<HWND> = ours.iter().copied().filter(|&h| IsWindowVisible(h).as_bool()).collect();
            if visible.is_empty() {
                return;
            }
            let flag_lost =
                visible.iter().any(|&h| GetWindowLongPtrW(h, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 == 0);
            let blocker = blocker_above(&visible);
            let covered = blocker.is_some() && blocker != self.unbeatable;
            if !flag_lost && !covered {
                return;
            }
            // Plein écran exclusif Direct3D ou session absente : ne pas lutter.
            if matches!(
                SHQueryUserNotificationState(),
                Ok(s) if s == QUNS_RUNNING_D3D_FULL_SCREEN || s == QUNS_NOT_PRESENT
            ) {
                return;
            }
            raise(&visible);
            if covered && blocker_above(&visible) == blocker {
                self.unbeatable = blocker;
            }
        }
    }
}

/// Remonte les fenêtres en tête de la bande « toujours au-dessus ». Sans
/// SWP_SHOWWINDOW (une fenêtre cachée le reste) ni activation.
pub(crate) fn raise(ours: &[HWND]) {
    for &h in ours {
        unsafe {
            let _ = SetWindowPos(
                h,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            );
        }
    }
}

/// Parcourt la pile depuis le haut jusqu'à nos fenêtres (rapide : elles sont
/// près du sommet) et renvoie la première fenêtre étrangère qui les recouvre.
fn blocker_above(ours: &[HWND]) -> Option<isize> {
    first_blocker(&window_stack(ours, false))
}

/// Une question ne peut pas être acceptée si sa fenêtre manque dans la pile
/// ou si une autre, y compris les réglages, en masque une partie.
pub(crate) fn unobscured(hwnd: HWND) -> bool {
    prompt_clear(&window_stack(&[hwnd], true), cloaked)
}

pub(super) fn exclude_from_capture(hwnd: HWND) -> bool {
    let mut affinity = 0;
    unsafe {
        SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE).is_ok()
            && GetWindowDisplayAffinity(hwnd, &mut affinity).is_ok()
            && affinity == WDA_EXCLUDEFROMCAPTURE.0
    }
}

/// Seuls le HUD et le carré DXGI exclus de la capture peuvent recouvrir la zone cliente.
pub(super) fn clear_for_capture(focus: super::windows::Focus, nudge: Option<isize>) -> bool {
    let stack = window_stack(&[HWND(focus.hwnd as *mut _)], true);
    capture_clear(stack, focus.client, nudge, cloaked)
}

fn capture_clear(mut stack: Vec<Layer>, client: super::Rect, nudge: Option<isize>, cloaked: impl Fn(isize) -> Option<bool>) -> bool {
    stack.retain(|l| !crate::hud::is_hud(l.id) && Some(l.id) != nudge);
    let Some(target) = stack.last_mut() else { return false };
    // Les bordures invisibles d’une fenêtre maximisée peuvent chevaucher la barre des tâches.
    let (left, top, right, bottom) = target.rect;
    let (x, y, w, h) = (client.x, client.y, client.w, client.h);
    if x < left || y < top || x + w > right || y + h > bottom { return false; }
    target.rect = (x, y, x + w, y + h);
    prompt_clear(&stack, cloaked)
}

/// Une fenêtre peut conserver WS_VISIBLE tout en étant masquée par le compositeur.
fn cloaked(id: isize) -> Option<bool> {
    use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
    let mut mask = 0u32;
    unsafe {
        DwmGetWindowAttribute(
            HWND(id as *mut _), DWMWA_CLOAKED, std::ptr::from_mut(&mut mask).cast(), size_of::<u32>() as u32,
        ).ok()?;
    }
    Some(mask != 0)
}

fn prompt_clear(stack: &[Layer], cloaked: impl Fn(isize) -> Option<bool>) -> bool {
    let Some((prompt, above)) = stack.split_last() else { return false };
    // En cas d’incertitude, refuser. Interroger le DWM seulement pour le HUD
    // et les fenêtres qui pourraient vraiment couvrir la question.
    prompt.ours && prompt.rect.0 < prompt.rect.2 && prompt.rect.1 < prompt.rect.3
        && cloaked(prompt.id) == Some(false)
        && !above.iter().any(|l| l.blocks && overlaps(l.rect, prompt.rect) && cloaked(l.id) != Some(true))
}

fn window_stack(ours: &[HWND], for_prompt: bool) -> Vec<Layer> {
    unsafe {
        let pid = GetCurrentProcessId();
        let mut stack = Vec::new();
        let mut left = ours.len();
        let mut next = GetTopWindow(None).ok();
        // Borner les HWND visités, même si la pile change et qu’aucune
        // fenêtre ne passe les filtres de visibilité.
        for _ in 0..2048 {
            let Some(h) = next else { break };
            if left == 0 { break; }
            let is_ours = ours.contains(&h);
            left -= is_ours as usize;
            let mut owner = 0u32;
            GetWindowThreadProcessId(h, Some(&mut owner as *mut u32));
            let blocks = !is_ours && (for_prompt || owner != pid) && IsWindowVisible(h).as_bool() && !IsIconic(h).as_bool();
            let mut r = RECT::default();
            if (is_ours || blocks) && GetWindowRect(h, &mut r).is_ok() {
                stack.push(Layer { id: h.0 as isize, ours: is_ours, blocks, rect: (r.left, r.top, r.right, r.bottom) });
            } else if for_prompt && (is_ours || blocks) {
                return Vec::new();
            }
            next = GetWindow(h, GW_HWNDNEXT).ok();
        }
        stack
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> windows::Win32::Foundation::LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

unsafe fn run(slot: Arc<AtomicU32>) {
    unsafe {
        let hinst = HINSTANCE(GetModuleHandleW(None).unwrap_or_default().0);
        let class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinst,
            lpszClassName: w!("AlbertBotOverlay"),
            ..Default::default()
        };
        if RegisterClassExW(&class) == 0 {
            return;
        }
        let mut msg = MSG::default();
        // Crée la file de messages du thread avant de publier son identifiant.
        let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
        slot.store(GetCurrentThreadId(), Ordering::Relaxed);

        let mut built_for: Vec<Screen> = Vec::new();
        let mut windows: Vec<HWND> = Vec::new();
        let mut guard = TopmostGuard::new();
        // Minuterie de thread, active seulement pendant l'affichage.
        let mut timer = 0usize;
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            match msg.message {
                WM_SHOW => {
                    // Écrans changés depuis la dernière fois : on reconstruit.
                    let now = screens();
                    if now != built_for {
                        windows.drain(..).for_each(|h| drop(DestroyWindow(h)));
                        let built: Option<Vec<HWND>> = now
                            .iter()
                            .flat_map(|&s| strips(s.2, s.3).into_iter().map(move |strip| (s, strip)))
                            .map(|(s, strip)| create_strip(hinst, s, strip))
                            .collect();
                        match built {
                            Some(all) => windows = all,
                            None => crate::note!("[overlay] bordure non affichée : exclusion des captures impossible"),
                        }
                        built_for = now;
                    }
                    for &h in &windows {
                        let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
                    }
                    // Une fenêtre réaffichée garde son ancien rang : la remonter.
                    raise(&windows);
                    guard.wake();
                    if timer == 0 && !windows.is_empty() {
                        timer = SetTimer(None, 0, POLL_MS, None);
                    }
                }
                WM_HIDE => {
                    if timer != 0 {
                        let _ = KillTimer(None, timer);
                        timer = 0;
                    }
                    for &h in &windows {
                        let _ = ShowWindow(h, SW_HIDE);
                    }
                }
                // Minuterie de thread (sans fenêtre) : jamais distribuée.
                WM_TIMER if msg.hwnd.is_invalid() => {
                    if msg.wParam.0 == timer {
                        guard.poll(&windows);
                    }
                }
                _ => {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn border_is_opaque_at_the_edge_and_fades_to_nothing() {
        assert_eq!(border_pixel(0) >> 24, 240);
        assert_eq!(border_pixel(1) >> 24, 240);
        assert!(border_pixel(12) >> 24 < 120);
        assert_eq!(border_pixel(24), 0);
        // Prémultiplié : aucune composante ne dépasse l'alpha.
        let p = border_pixel(5);
        assert!((p >> 16 & 0xff) <= p >> 24);
    }

    fn layer(id: isize, ours: bool, blocks: bool, rect: (i32, i32, i32, i32)) -> Layer {
        Layer { id, ours, blocks, rect }
    }

    #[test]
    fn blocker_must_be_above_and_overlap_one_of_ours() {
        let hud = (0, 0, 100, 100);
        // Au-dessus et chevauchante : bloque.
        assert_eq!(first_blocker(&[layer(1, false, true, (50, 50, 200, 200)), layer(9, true, false, hud)]), Some(1));
        // Au-dessus mais ailleurs, ou juste au bord : ne bloque pas.
        assert_eq!(first_blocker(&[layer(1, false, true, (100, 0, 200, 100)), layer(9, true, false, hud)]), None);
        // En dessous : ne bloque pas.
        assert_eq!(first_blocker(&[layer(9, true, false, hud), layer(1, false, true, hud)]), None);
        // Invisible, réduite ou de notre processus : ignorée.
        assert_eq!(first_blocker(&[layer(1, false, false, hud), layer(9, true, false, hud)]), None);
        // Entre deux de nos fenêtres : bloque celle du dessous.
        let s = [layer(8, true, false, (0, 0, 10, 10)), layer(2, false, true, hud), layer(9, true, false, hud)];
        assert_eq!(first_blocker(&s), Some(2));
    }

    #[test]
    fn maximized_capture_checks_only_the_client_and_never_ignores_another_window() {
        let client = crate::desktop::Rect { x: 0, y: 0, w: 1920, h: 1040 };
        let window = layer(9, true, false, (-8, -8, 1928, 1048));
        let taskbar = layer(1, false, true, (0, 1040, 1920, 1080));
        let nudge = layer(2, false, true, (8, 8, 40, 40));
        let clear = |stack| capture_clear(stack, client, Some(nudge.id), |_| Some(false));
        assert!(clear(vec![taskbar, nudge, window]));
        assert!(!clear(vec![layer(3, false, true, nudge.rect), window]));
        assert!(!clear(vec![layer(1, false, true, (0, 1039, 1920, 1080)), window]));
        assert!(!clear(vec![taskbar, nudge]));
        assert!(!clear(vec![layer(9, true, false, (1, 0, 1920, 1040))]));
    }

    #[test]
    fn a_missing_or_partly_covered_prompt_cannot_be_approved() {
        let prompt_clear = |stack: &[Layer]| super::prompt_clear(stack, |_| Some(false));
        let prompt = layer(9, true, false, (0, 0, 420, 196));
        assert!(prompt_clear(&[prompt]));
        assert!(prompt_clear(&[layer(1, false, true, (420, 0, 520, 200)), prompt]));
        assert!(!prompt_clear(&[layer(1, false, true, (419, 0, 520, 200)), prompt]));
        assert!(!prompt_clear(&[]));
        assert!(!prompt_clear(&[layer(1, false, true, (420, 0, 520, 200))]));
        assert!(!prompt_clear(&[layer(9, true, false, (0, 0, 0, 0))]));
    }

    #[test]
    fn prompt_requires_an_uncloaked_hud_and_no_uncertain_cover() {
        let prompt = layer(9, true, false, (0, 0, 420, 196));
        let other = layer(1, false, true, (419, 0, 620, 200));
        assert!(!prompt_clear(&[prompt], |_| Some(true)));
        assert!(!prompt_clear(&[prompt], |_| None));
        for (cover, accepted) in [(Some(true), true), (Some(false), false), (None, false)] {
            assert_eq!(prompt_clear(&[other, prompt], |id| if id == 9 { Some(false) } else { cover }), accepted);
        }
        let away = layer(1, false, true, (420, 0, 620, 200));
        assert!(prompt_clear(&[away, prompt], |id| { assert_eq!(id, 9); Some(false) }));
    }

    #[test]
    fn schedule_checks_on_foreground_change_then_periodically() {
        let t0 = std::time::Instant::now();
        let mut s = Schedule { foreground: 0, next: None };
        assert_eq!(s.due(1, t0), (true, true));
        assert_eq!(s.due(1, t0 + RECHECK / 2), (false, false));
        assert_eq!(s.due(1, t0 + RECHECK), (true, false));
        assert_eq!(s.due(1, t0 + RECHECK + PERIOD / 2), (false, false));
        assert_eq!(s.due(1, t0 + RECHECK + PERIOD), (true, false));
        assert_eq!(s.due(2, t0 + RECHECK + PERIOD), (true, true));
        // wake() : vérification immédiate.
        s.next = None;
        assert_eq!(s.due(2, t0 + RECHECK + PERIOD), (true, false));
    }

    #[test]
    fn strips_cover_the_frame_without_overlap() {
        let area: i32 = strips(1920, 1080).iter().map(|s| s.2 * s.3).sum();
        assert_eq!(area, 1920 * 1080 - (1920 - 48) * (1080 - 48));
    }
}
