//! Repro v4 : la Z-order réelle est-elle topmost malgré le bit ex-style manquant ?
use windows::core::w;
use windows::Win32::Foundation::*;
use windows::Win32::UI::WindowsAndMessaging::*;

unsafe extern "system" fn shim(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

fn zorder_contains(w2: HWND) -> (usize, usize) {
    // (position de w2 dans la Z-order, nombre de fenêtres) — EnumWindows = Z-order du plus haut au plus bas
    unsafe {
        unsafe extern "system" fn cb(hwnd: HWND, lp: LPARAM) -> windows::core::BOOL {
            unsafe {
                let order = &mut *(lp.0 as *mut Vec<HWND>);
                order.push(hwnd);
                true.into()
            }
        }
        let mut order_ptr: Vec<HWND> = Vec::new();
        let _ = EnumWindows(Some(cb), LPARAM(std::ptr::addr_of_mut!(order_ptr) as isize));
        let pos = order_ptr.iter().position(|h| *h == w2);
        (pos.unwrap_or(usize::MAX), order_ptr.len())
    }
}

fn main() {
    unsafe {
        let class_name = w!("Repro4Class");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(shim),
            hInstance: HINSTANCE::default(),
            lpszClassName: class_name,
            ..Default::default()
        };
        RegisterClassW(&wc);
        let w1 = CreateWindowExW(WINDOW_EX_STYLE(0), class_name, w!("W1"), WINDOW_STYLE(0),
            50, 50, 300, 200, None, None, Some(HINSTANCE::default()), None).unwrap();
        let w2 = CreateWindowExW(WINDOW_EX_STYLE(0), class_name, w!("W2"), WINDOW_STYLE(0),
            400, 50, 300, 200, None, None, Some(HINSTANCE::default()), None).unwrap();

        let (p0, n0) = zorder_contains(w2);
        println!("avant: position w2 = {p0}/{n0} (0 = plus haut)");

        // tentative de topmost sur w2
        let swp = SetWindowPos(w2, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        let ex = GetWindowLongPtrW(w2, GWL_EXSTYLE) as u32;
        let (p1, n1) = zorder_contains(w2);
        println!("après SetPos(HWND_TOPMOST) ok={}: ex={ex:08X} topmost_bit={} | position w2 = {p1}/{n1}",
            swp.is_ok(), ex & WS_EX_TOPMOST.0 != 0);

        // remise en ordre normal puis contrôle : SetWindowPos(w1, HWND_TOP) doit passer w1 au-dessus
        let _ = SetWindowPos(w1, Some(HWND_TOP), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        let (p2, _) = zorder_contains(w2);
        println!("après SetPos(w1, HWND_TOP): position w2 = {p2} (1 = w1 au-dessus de w2)");

        let _ = DestroyWindow(w1);
        let _ = DestroyWindow(w2);
    }
}
