#![cfg_attr(not(test), windows_subsystem = "windows")]

use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::ptr::null;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

const CPS_MIN: u32 = 5;
const CPS_MAX: u32 = 100;
const DEFAULT_CPS: u32 = 10;
const DEFAULT_TOGGLE_VK: u32 = 0x75; // F6
const DEFAULT_ACTION_VK: u32 = 0x01; // Left Mouse

const ID_BTN_TOGGLE: usize = 101;
const ID_BTN_ACTION: usize = 102;
const ID_EDIT_CPS: usize = 103;
const ID_BTN_CPS_DEC: usize = 104;
const ID_BTN_CPS_INC: usize = 107;
const ID_LBL_STATUS: usize = 105;
const ID_BTN_SAVE: usize = 106;

const WM_APP_UPDATE_UI: u32 = 0x8001;

#[derive(Clone, Copy, PartialEq, Eq)]
enum CaptureMode {
    None,
    Toggle,
    Action,
}

struct AppState {
    toggle_vk: u32,
    action_vk: u32,
    cps: u32,
    running: bool,
    capturing: CaptureMode,
    status_note: Option<&'static str>,
    hwnd: isize,
}

struct Shared {
    state: Mutex<AppState>,
    cv: Condvar,
}

static SHARED: OnceLock<Arc<Shared>> = OnceLock::new();
static QUITTING: AtomicBool = AtomicBool::new(false);

fn shared() -> &'static Arc<Shared> {
    SHARED.get_or_init(|| {
        let (toggle_vk, action_vk, cps) = load_config();
        Arc::new(Shared {
            state: Mutex::new(AppState {
                toggle_vk,
                action_vk,
                cps,
                running: false,
                capturing: CaptureMode::None,
                status_note: None,
                hwnd: 0,
            }),
            cv: Condvar::new(),
        })
    })
}

fn config_path() -> Option<std::path::PathBuf> {
    std::env::current_exe().ok().map(|p| p.with_extension("cfg"))
}

pub fn format_config(toggle_vk: u32, action_vk: u32, cps: u32) -> String {
    format!("{toggle_vk},{action_vk},{}", clamp_cps(cps))
}

pub fn parse_config(text: &str) -> Option<(u32, u32, u32)> {
    let mut parts = text.trim().split(',');
    let t = parts.next()?.trim().parse::<u32>().ok()?;
    let a = parts.next()?.trim().parse::<u32>().ok()?;
    let c = parts.next()?.trim().parse::<u32>().ok()?;
    if parts.next().is_some() || validate_keys(t, a).is_err() {
        return None;
    }
    Some((t, a, clamp_cps(c)))
}

fn load_config() -> (u32, u32, u32) {
    config_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| parse_config(&s))
        .unwrap_or((DEFAULT_TOGGLE_VK, DEFAULT_ACTION_VK, DEFAULT_CPS))
}

fn save_config(toggle_vk: u32, action_vk: u32, cps: u32) -> Result<(), &'static str> {
    let path = config_path().ok_or("Error: Could not locate config path")?;
    std::fs::write(path, format_config(toggle_vk, action_vk, cps))
        .map_err(|_| "Error: Could not save config")
}

pub fn clamp_cps(cps: u32) -> u32 {
    cps.clamp(CPS_MIN, CPS_MAX)
}

pub fn interval_us(cps: u32) -> u64 {
    1_000_000 / clamp_cps(cps) as u64
}

pub fn validate_keys(toggle_vk: u32, action_vk: u32) -> Result<(), &'static str> {
    if toggle_vk == 0 || action_vk == 0 {
        return Err("Error: Key cannot be empty");
    }
    if toggle_vk == 0x01 {
        return Err("Error: Toggle key cannot be Left Mouse");
    }
    if toggle_vk == action_vk {
        return Err("Error: Target key cannot match Toggle key");
    }
    Ok(())
}

fn is_mouse_vk(vk: u32) -> bool {
    matches!(vk, 0x01 | 0x02 | 0x04 | 0x05 | 0x06)
}

pub fn vk_name(vk: u32) -> String {
    match vk {
        0x01 => "Left Mouse".into(),
        0x02 => "Right Mouse".into(),
        0x04 => "Middle Mouse".into(),
        0x05 => "Mouse X1".into(),
        0x06 => "Mouse X2".into(),
        0x08 => "Backspace".into(),
        0x09 => "Tab".into(),
        0x0D => "Enter".into(),
        0x10 | 0xA0 | 0xA1 => "Shift".into(),
        0x11 | 0xA2 | 0xA3 => "Ctrl".into(),
        0x12 | 0xA4 | 0xA5 => "Alt".into(),
        0x14 => "Caps Lock".into(),
        0x1B => "Esc".into(),
        0x20 => "Space".into(),
        0x21 => "Page Up".into(),
        0x22 => "Page Down".into(),
        0x23 => "End".into(),
        0x24 => "Home".into(),
        0x25 => "Left".into(),
        0x26 => "Up".into(),
        0x27 => "Right".into(),
        0x28 => "Down".into(),
        0x2D => "Insert".into(),
        0x2E => "Delete".into(),
        0x70..=0x87 => format!("F{}", vk - 0x6F),
        _ => {
            let scan = unsafe { MapVirtualKeyW(vk, 0) };
            let mut buf = [0u16; 64];
            let len = unsafe { GetKeyNameTextW((scan << 16) as i32, buf.as_mut_ptr(), 64) };
            if len > 0 {
                String::from_utf16_lossy(&buf[..len as usize])
            } else {
                format!("VK 0x{vk:02X}")
            }
        }
    }
}

fn normalize_vk(vk: u32) -> u32 {
    match vk {
        0xA0 | 0xA1 => 0x10, // L/R Shift -> VK_SHIFT
        0xA2 | 0xA3 => 0x11, // L/R Ctrl -> VK_CONTROL
        0xA4 | 0xA5 => 0x12, // L/R Alt -> VK_MENU
        _ => vk,
    }
}

// --- Win32 FFI ---
type HWND = isize;
type HINSTANCE = isize;
type HHOOK = isize;
type HFONT = isize;
type WPARAM = usize;
type LPARAM = isize;
type LRESULT = isize;

#[repr(C)]
struct WNDCLASSW {
    style: u32,
    lpfn_wnd_proc: Option<unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT>,
    cb_cls_extra: i32,
    cb_wnd_extra: i32,
    h_instance: HINSTANCE,
    h_icon: isize,
    h_cursor: isize,
    h_br_background: isize,
    lpsz_menu_name: *const u16,
    lpsz_class_name: *const u16,
}

#[repr(C)]
struct POINT {
    x: i32,
    y: i32,
}

#[repr(C)]
struct MSG {
    hwnd: HWND,
    message: u32,
    w_param: WPARAM,
    l_param: LPARAM,
    time: u32,
    pt: POINT,
}

#[repr(C)]
struct KBDLLHOOKSTRUCT {
    vk_code: u32,
    scan_code: u32,
    flags: u32,
    time: u32,
    dw_extra_info: usize,
}

#[repr(C)]
struct MSLLHOOKSTRUCT {
    pt: POINT,
    mouse_data: u32,
    flags: u32,
    time: u32,
    dw_extra_info: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct MOUSEINPUT {
    dx: i32,
    dy: i32,
    mouse_data: u32,
    dw_flags: u32,
    time: u32,
    dw_extra_info: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct KEYBDINPUT {
    w_vk: u16,
    w_scan: u16,
    dw_flags: u32,
    time: u32,
    dw_extra_info: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
union INPUT_UNION {
    mi: MOUSEINPUT,
    ki: KEYBDINPUT,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct INPUT {
    r#type: u32,
    u: INPUT_UNION,
}

#[repr(C)]
struct RECT {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[repr(C)]
struct DRAWITEMSTRUCT {
    ctl_type: u32,
    ctl_id: u32,
    item_id: u32,
    item_action: u32,
    item_state: u32,
    hwnd_item: HWND,
    hdc: isize,
    rc_item: RECT,
    item_data: usize,
}

#[cfg(target_pointer_width = "64")]
const _: () = assert!(size_of::<DRAWITEMSTRUCT>() == 64);

#[cfg(target_pointer_width = "64")]
const _: () = assert!(size_of::<INPUT>() == 40);

#[link(name = "user32")]
extern "system" {
    fn RegisterClassW(lpWndClass: *const WNDCLASSW) -> u16;
    fn CreateWindowExW(
        ex_style: u32,
        class_name: *const u16,
        window_name: *const u16,
        style: u32,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        parent: HWND,
        menu: isize,
        instance: HINSTANCE,
        param: *const c_void,
    ) -> HWND;
    fn DefWindowProcW(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT;
    fn GetMessageW(msg: *mut MSG, hwnd: HWND, min: u32, max: u32) -> i32;
    fn TranslateMessage(msg: *const MSG) -> i32;
    fn DispatchMessageW(msg: *const MSG) -> LRESULT;
    fn PostQuitMessage(exit_code: i32);
    fn PostMessageW(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> i32;
    fn SendMessageW(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT;
    fn GetDlgItem(hwnd: HWND, id: i32) -> HWND;
    fn SetWindowTextW(hwnd: HWND, text: *const u16) -> i32;
    fn GetWindowTextW(hwnd: HWND, buf: *mut u16, max_count: i32) -> i32;
    fn EnableWindow(hwnd: HWND, enable: i32) -> i32;
    fn InvalidateRect(hwnd: HWND, rect: *const RECT, erase: i32) -> i32;
    fn FillRect(hdc: isize, lprc: *const RECT, hbr: isize) -> i32;
    fn DrawTextW(hdc: isize, lpch_text: *const u16, cch_text: i32, lprc: *mut RECT, format: u32) -> i32;
    fn LoadCursorW(instance: HINSTANCE, name: *const u16) -> isize;
    fn LoadIconW(instance: HINSTANCE, name: *const u16) -> isize;
    fn SetWindowsHookExW(
        id_hook: i32,
        lpfn: unsafe extern "system" fn(i32, WPARAM, LPARAM) -> LRESULT,
        hmod: HINSTANCE,
        thread_id: u32,
    ) -> HHOOK;
    fn UnhookWindowsHookEx(hhk: HHOOK) -> i32;
    fn CallNextHookEx(hhk: HHOOK, n_code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT;
    fn SendInput(c_inputs: u32, p_inputs: *const INPUT, cb_size: i32) -> u32;
    fn GetAsyncKeyState(v_key: i32) -> i16;
    fn MapVirtualKeyW(u_code: u32, u_map_type: u32) -> u32;
    fn GetKeyNameTextW(l_param: i32, lp_string: *mut u16, cch_size: i32) -> i32;
}

#[link(name = "kernel32")]
extern "system" {
    fn GetModuleHandleW(name: *const u16) -> HINSTANCE;
}

#[link(name = "gdi32")]
extern "system" {
    fn CreateFontW(
        h: i32,
        w: i32,
        esc: i32,
        ori: i32,
        weight: i32,
        italic: u32,
        underline: u32,
        strike: u32,
        charset: u32,
        out_prec: u32,
        clip_prec: u32,
        quality: u32,
        pitch: u32,
        face: *const u16,
    ) -> HFONT;
    fn DeleteObject(obj: isize) -> i32;
    fn CreateSolidBrush(color: u32) -> isize;
    fn CreatePen(style: i32, width: i32, color: u32) -> isize;
    fn SelectObject(hdc: isize, obj: isize) -> isize;
    fn RoundRect(hdc: isize, l: i32, t: i32, r: i32, b: i32, w: i32, h: i32) -> i32;
    fn Ellipse(hdc: isize, l: i32, t: i32, r: i32, b: i32) -> i32;
    fn SetTextColor(hdc: isize, color: u32) -> u32;
    fn SetBkMode(hdc: isize, mode: i32) -> i32;
    fn SetBkColor(hdc: isize, color: u32) -> u32;
}

#[link(name = "dwmapi")]
extern "system" {
    fn DwmSetWindowAttribute(hwnd: HWND, attr: u32, val: *const c_void, size: u32) -> i32;
}

#[link(name = "winmm")]
extern "system" {
    fn timeBeginPeriod(u_period: u32) -> u32;
    fn timeEndPeriod(u_period: u32) -> u32;
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn set_ctrl_text(hwnd: HWND, id: usize, text: &str) {
    unsafe {
        let ctrl = GetDlgItem(hwnd, id as i32);
        if ctrl != 0 {
            let w = wide(text);
            SetWindowTextW(ctrl, w.as_ptr());
        }
    }
}

fn send_action(vk: u32) {
    let inputs = if is_mouse_vk(vk) {
        let (down_flag, up_flag, data) = match vk {
            0x01 => (0x0002, 0x0004, 0),    // LEFTDOWN / LEFTUP
            0x02 => (0x0008, 0x0010, 0),    // RIGHTDOWN / RIGHTUP
            0x04 => (0x0020, 0x0040, 0),    // MIDDLEDOWN / MIDDLEUP
            0x05 => (0x0080, 0x0100, 1),    // XDOWN / XUP (XBUTTON1)
            0x06 => (0x0080, 0x0100, 2),    // XDOWN / XUP (XBUTTON2)
            _ => return,
        };
        [
            INPUT {
                r#type: 0, // INPUT_MOUSE
                u: INPUT_UNION {
                    mi: MOUSEINPUT {
                        dx: 0,
                        dy: 0,
                        mouse_data: data,
                        dw_flags: down_flag,
                        time: 0,
                        dw_extra_info: 0,
                    },
                },
            },
            INPUT {
                r#type: 0,
                u: INPUT_UNION {
                    mi: MOUSEINPUT {
                        dx: 0,
                        dy: 0,
                        mouse_data: data,
                        dw_flags: up_flag,
                        time: 0,
                        dw_extra_info: 0,
                    },
                },
            },
        ]
    } else {
        let scan = unsafe { MapVirtualKeyW(vk, 0) as u16 };
        let ext = if matches!(vk, 0x21..=0x28 | 0x2D | 0x2E) {
            0x0001 // KEYEVENTF_EXTENDEDKEY
        } else {
            0
        };
        [
            INPUT {
                r#type: 1, // INPUT_KEYBOARD
                u: INPUT_UNION {
                    ki: KEYBDINPUT {
                        w_vk: vk as u16,
                        w_scan: scan,
                        dw_flags: ext,
                        time: 0,
                        dw_extra_info: 0,
                    },
                },
            },
            INPUT {
                r#type: 1,
                u: INPUT_UNION {
                    ki: KEYBDINPUT {
                        w_vk: vk as u16,
                        w_scan: scan,
                        dw_flags: 0x0002 | ext, // KEYEVENTF_KEYUP
                        time: 0,
                        dw_extra_info: 0,
                    },
                },
            },
        ]
    };

    unsafe {
        SendInput(2, inputs.as_ptr(), size_of::<INPUT>() as i32);
    }
}

fn handle_captured_key(vk: u32, is_down: bool) -> bool {
    let vk = normalize_vk(vk);
    let sh = shared();
    let mut st = sh.state.lock().unwrap();

    if st.capturing == CaptureMode::None {
        return false;
    }
    if !is_down {
        return true;
    }
    if vk == 0x1B {
        // Esc cancels capture
        st.capturing = CaptureMode::None;
        st.status_note = None;
    } else {
        let (new_toggle, new_action) = match st.capturing {
            CaptureMode::Toggle => (vk, st.action_vk),
            CaptureMode::Action => (st.toggle_vk, vk),
            CaptureMode::None => unreachable!(),
        };
        match validate_keys(new_toggle, new_action) {
            Ok(()) => {
                st.toggle_vk = new_toggle;
                st.action_vk = new_action;
                st.capturing = CaptureMode::None;
                st.status_note = None;
            }
            Err(err) => {
                st.capturing = CaptureMode::None;
                st.status_note = Some(err);
            }
        }
    }
    let hwnd = st.hwnd;
    drop(st);
    if hwnd != 0 {
        unsafe { PostMessageW(hwnd, WM_APP_UPDATE_UI, 0, 0) };
    }
    true
}

unsafe extern "system" fn kbd_hook(n_code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if n_code >= 0 {
        let kbd = &*(lp as *const KBDLLHOOKSTRUCT);
        // Ignore injected events (LLKHF_INJECTED = 0x10)
        if (kbd.flags & 0x10) == 0 {
            let is_down = wp == 0x0100 || wp == 0x0104; // WM_KEYDOWN / WM_SYSKEYDOWN
            let is_up = wp == 0x0101 || wp == 0x0105; // WM_KEYUP / WM_SYSKEYUP
            if (is_down || is_up) && handle_captured_key(kbd.vk_code, is_down) {
                return 1;
            }
        }
    }
    CallNextHookEx(0, n_code, wp, lp)
}

unsafe extern "system" fn mouse_hook(n_code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if n_code >= 0 {
        let ms = &*(lp as *const MSLLHOOKSTRUCT);
        // Ignore injected events (LLMHF_INJECTED = 0x01)
        if (ms.flags & 0x01) == 0 {
            let (vk, is_down) = match wp as u32 {
                0x0201 => (0x01, true),  // WM_LBUTTONDOWN
                0x0202 => (0x01, false), // WM_LBUTTONUP
                0x0204 => (0x02, true),  // WM_RBUTTONDOWN
                0x0205 => (0x02, false), // WM_RBUTTONUP
                0x0207 => (0x04, true),  // WM_MBUTTONDOWN
                0x0208 => (0x04, false), // WM_MBUTTONUP
                0x020B => {
                    let xbtn = (ms.mouse_data >> 16) & 0xFFFF;
                    (if xbtn == 2 { 0x06 } else { 0x05 }, true)
                }
                0x020C => {
                    let xbtn = (ms.mouse_data >> 16) & 0xFFFF;
                    (if xbtn == 2 { 0x06 } else { 0x05 }, false)
                }
                _ => (0, false),
            };
            if vk != 0 && handle_captured_key(vk, is_down) {
                return 1;
            }
        }
    }
    CallNextHookEx(0, n_code, wp, lp)
}

fn refresh_ui(hwnd: HWND) {
    let sh = shared();
    let st = sh.state.lock().unwrap();

    let toggle_txt = if st.capturing == CaptureMode::Toggle {
        "Press any key/click... (Esc)".to_string()
    } else {
        vk_name(st.toggle_vk)
    };
    let action_txt = if st.capturing == CaptureMode::Action {
        "Press any key/click... (Esc)".to_string()
    } else {
        vk_name(st.action_vk)
    };

    set_ctrl_text(hwnd, ID_BTN_TOGGLE, &toggle_txt);
    set_ctrl_text(hwnd, ID_BTN_ACTION, &action_txt);

    let status_txt = if let Some(note) = st.status_note {
        note.to_string()
    } else if st.running {
        format!(
            "Status: RUNNING ({} @ {} CPS)",
            vk_name(st.action_vk),
            st.cps
        )
    } else {
        format!("Status: OFF (Press {} to toggle)", vk_name(st.toggle_vk))
    };
    set_ctrl_text(hwnd, ID_LBL_STATUS, &status_txt);

    unsafe {
        let disable = if st.running { 0 } else { 1 };
        EnableWindow(GetDlgItem(hwnd, ID_BTN_TOGGLE as i32), disable);
        EnableWindow(GetDlgItem(hwnd, ID_BTN_ACTION as i32), disable);
        EnableWindow(GetDlgItem(hwnd, ID_EDIT_CPS as i32), disable);
        EnableWindow(GetDlgItem(hwnd, ID_BTN_CPS_DEC as i32), disable);
        EnableWindow(GetDlgItem(hwnd, ID_BTN_CPS_INC as i32), disable);
        EnableWindow(GetDlgItem(hwnd, ID_BTN_SAVE as i32), disable);
        InvalidateRect(hwnd, null(), 1);
    }
}

fn read_and_clamp_cps(hwnd: HWND, update_edit: bool) {
    let mut buf = [0u16; 32];
    let len = unsafe { GetWindowTextW(GetDlgItem(hwnd, ID_EDIT_CPS as i32), buf.as_mut_ptr(), 32) };
    let text = String::from_utf16_lossy(&buf[..len.max(0) as usize]);
    if let Ok(val) = text.trim().parse::<u32>() {
        let clamped = clamp_cps(val);
        {
            let mut st = shared().state.lock().unwrap();
            st.cps = clamped;
        }
        if update_edit && clamped != val {
            set_ctrl_text(hwnd, ID_EDIT_CPS, &clamped.to_string());
        }
    } else if update_edit {
        let cps = shared().state.lock().unwrap().cps;
        set_ctrl_text(hwnd, ID_EDIT_CPS, &cps.to_string());
    }
}

const CLR_BG: u32 = 0x0024201E;      // #1E2024 matte slate
const CLR_WELL: u32 = 0x00302B28;    // #282B30 control well
const CLR_PRESS: u32 = 0x003E3733;   // #33373E pressed well
const CLR_BORDER: u32 = 0x00443C38;  // #383C44 hairline
const CLR_TEXT: u32 = 0x00F2EEEC;    // #ECEEF2 primary text
const CLR_MUTED: u32 = 0x00A3968F;   // #8F96A3 muted label
const CLR_AMBER: u32 = 0x003C9AE5;   // #E59A3C running accent
const CLR_BLUE: u32 = 0x00D9904A;    // #4A90D9 capture / focus
const CLR_GREEN: u32 = 0x007DAF4C;   // #4CAF7D saved
const CLR_RED: u32 = 0x005A5AE0;     // #E05A5A error

static mut UI_FONT: HFONT = 0;
static mut BOLD_FONT: HFONT = 0;
static mut BG_BRUSH: isize = 0;
static mut WELL_BRUSH: isize = 0;
static mut PRESS_BRUSH: isize = 0;
static mut BORDER_PEN: isize = 0;
static mut BLUE_PEN: isize = 0;
static mut AMBER_PEN: isize = 0;
static mut HK_KBD: HHOOK = 0;
static mut HK_MOUSE: HHOOK = 0;

unsafe fn set_capture_hooks(enable: bool) {
    if enable {
        let inst = GetModuleHandleW(null());
        if HK_KBD == 0 {
            HK_KBD = SetWindowsHookExW(13, kbd_hook, inst, 0);
        }
        if HK_MOUSE == 0 {
            HK_MOUSE = SetWindowsHookExW(14, mouse_hook, inst, 0);
        }
    } else {
        if HK_KBD != 0 {
            UnhookWindowsHookEx(HK_KBD);
            HK_KBD = 0;
        }
        if HK_MOUSE != 0 {
            UnhookWindowsHookEx(HK_MOUSE);
            HK_MOUSE = 0;
        }
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        0x0001 => {
            // WM_CREATE
            let dark: i32 = 1;
            let _ = DwmSetWindowAttribute(hwnd, 20, &dark as *const i32 as *const c_void, 4);

            let inst = GetModuleHandleW(null());
            let font_name = wide("Segoe UI");
            UI_FONT = CreateFontW(
                -14, 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, font_name.as_ptr(),
            );
            BOLD_FONT = CreateFontW(
                -15, 0, 0, 0, 600, 0, 0, 0, 1, 0, 0, 5, 0, font_name.as_ptr(),
            );
            BG_BRUSH = CreateSolidBrush(CLR_BG);
            WELL_BRUSH = CreateSolidBrush(CLR_WELL);
            PRESS_BRUSH = CreateSolidBrush(CLR_PRESS);
            BORDER_PEN = CreatePen(0, 1, CLR_BORDER);
            BLUE_PEN = CreatePen(0, 1, CLR_BLUE);
            AMBER_PEN = CreatePen(0, 1, CLR_AMBER);

            let static_cls = wide("STATIC");
            let btn_cls = wide("BUTTON");
            let edit_cls = wide("EDIT");

            let add_ctrl = |cls: &[u16], text: &str, style: u32, x: i32, y: i32, w: i32, h: i32, id: usize, font: HFONT| {
                let txt = wide(text);
                let c = CreateWindowExW(
                    0,
                    cls.as_ptr(),
                    txt.as_ptr(),
                    0x50000000 | style, // WS_CHILD | WS_VISIBLE
                    x,
                    y,
                    w,
                    h,
                    hwnd,
                    id as isize,
                    inst,
                    null(),
                );
                SendMessageW(c, 0x0030, font as WPARAM, 1); // WM_SETFONT
                c
            };

            add_ctrl(&static_cls, "Toggle Hotkey", 0x0200, 20, 20, 120, 32, 201, UI_FONT);
            add_ctrl(&btn_cls, "", 0x000B, 148, 20, 192, 32, ID_BTN_TOGGLE, BOLD_FONT);

            add_ctrl(&static_cls, "Target Key / Click", 0x0200, 20, 64, 120, 32, 202, UI_FONT);
            add_ctrl(&btn_cls, "", 0x000B, 148, 64, 192, 32, ID_BTN_ACTION, BOLD_FONT);

            let initial_cps = shared().state.lock().unwrap().cps;
            add_ctrl(&static_cls, "Clicks / Sec (5–100)", 0x0200, 20, 108, 124, 32, 203, UI_FONT);
            add_ctrl(&btn_cls, "−", 0x000B, 148, 108, 36, 32, ID_BTN_CPS_DEC, BOLD_FONT);
            add_ctrl(
                &edit_cls,
                &initial_cps.to_string(),
                0x2000 | 0x0001 | 0x00010000, // ES_NUMBER | ES_CENTER | WS_TABSTOP
                190,
                113,
                108,
                22,
                ID_EDIT_CPS,
                BOLD_FONT,
            );
            add_ctrl(&btn_cls, "+", 0x000B, 304, 108, 36, 32, ID_BTN_CPS_INC, BOLD_FONT);

            add_ctrl(&static_cls, "", 0x000D, 20, 158, 320, 26, ID_LBL_STATUS, UI_FONT); // SS_OWNERDRAW
            add_ctrl(&btn_cls, "Save as Default", 0x000B, 20, 198, 320, 34, ID_BTN_SAVE, BOLD_FONT);
            refresh_ui(hwnd);
            0
        }
        0x0014 => {
            // WM_ERASEBKGND
            let mut rc = RECT { left: 0, top: 0, right: 360, bottom: 260 };
            FillRect(wp as isize, &rc, BG_BRUSH);
            rc.left = 190;
            rc.top = 108;
            rc.right = 298;
            rc.bottom = 140;
            SelectObject(wp as isize, WELL_BRUSH);
            SelectObject(wp as isize, BORDER_PEN);
            RoundRect(wp as isize, rc.left, rc.top, rc.right, rc.bottom, 6, 6);
            1
        }
        0x0138 | 0x0133 => {
            // WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT
            let hdc = wp as isize;
            if msg == 0x0133 {
                SetTextColor(hdc, CLR_TEXT);
                SetBkColor(hdc, CLR_WELL);
                WELL_BRUSH
            } else {
                SetTextColor(hdc, CLR_MUTED);
                SetBkMode(hdc, 1); // TRANSPARENT
                BG_BRUSH
            }
        }
        0x002B => {
            // WM_DRAWITEM
            let dis = &*(lp as *const DRAWITEMSTRUCT);
            let id = dis.ctl_id as usize;
            let hdc = dis.hdc;
            let mut rc = RECT {
                left: dis.rc_item.left,
                top: dis.rc_item.top,
                right: dis.rc_item.right,
                bottom: dis.rc_item.bottom,
            };
            FillRect(hdc, &rc, BG_BRUSH);

            let (capturing, running, note) = {
                let st = shared().state.lock().unwrap();
                (st.capturing, st.running, st.status_note)
            };

            if id == ID_LBL_STATUS {
                let dot_clr = if let Some(n) = note {
                    if n.starts_with("Error:") { CLR_RED } else { CLR_GREEN }
                } else if running {
                    CLR_AMBER
                } else {
                    CLR_MUTED
                };
                let dot_brush = CreateSolidBrush(dot_clr);
                let dot_pen = CreatePen(0, 1, dot_clr);
                SelectObject(hdc, dot_brush);
                SelectObject(hdc, dot_pen);
                let cy = (rc.top + rc.bottom) / 2;
                Ellipse(hdc, rc.left + 2, cy - 4, rc.left + 10, cy + 4);
                DeleteObject(dot_brush);
                DeleteObject(dot_pen);

                let mut buf = [0u16; 128];
                let len = GetWindowTextW(dis.hwnd_item, buf.as_mut_ptr(), 128);
                let mut trc = RECT { left: rc.left + 18, top: rc.top, right: rc.right, bottom: rc.bottom };
                SetBkMode(hdc, 1);
                SetTextColor(hdc, if running || note.is_some() { CLR_TEXT } else { CLR_MUTED });
                DrawTextW(hdc, buf.as_ptr(), len, &mut trc, 0x20 | 0x04); // DT_SINGLELINE | DT_VCENTER
                return 1;
            }

            let pressed = (dis.item_state & 0x0001) != 0; // ODS_SELECTED
            let disabled = (dis.item_state & 0x0004) != 0; // ODS_DISABLED
            let is_capturing = (id == ID_BTN_TOGGLE && capturing == CaptureMode::Toggle)
                || (id == ID_BTN_ACTION && capturing == CaptureMode::Action);

            let fill = if pressed { PRESS_BRUSH } else { WELL_BRUSH };
            let pen = if is_capturing {
                BLUE_PEN
            } else if running && (id == ID_BTN_TOGGLE || id == ID_BTN_ACTION) {
                AMBER_PEN
            } else {
                BORDER_PEN
            };
            SelectObject(hdc, fill);
            SelectObject(hdc, pen);
            RoundRect(hdc, rc.left, rc.top, rc.right, rc.bottom, 6, 6);

            let mut buf = [0u16; 64];
            let len = GetWindowTextW(dis.hwnd_item, buf.as_mut_ptr(), 64);
            SetBkMode(hdc, 1);
            SetTextColor(
                hdc,
                if is_capturing {
                    CLR_BLUE
                } else if disabled {
                    CLR_MUTED
                } else {
                    CLR_TEXT
                },
            );
            DrawTextW(hdc, buf.as_ptr(), len, &mut rc, 0x01 | 0x04 | 0x20); // DT_CENTER | DT_VCENTER | DT_SINGLELINE
            1
        }
        0x0111 => {
            // WM_COMMAND
            let id = wp & 0xFFFF;
            let code = (wp >> 16) & 0xFFFF;
            match (id, code) {
                (ID_BTN_TOGGLE, 0) => {
                    let mut st = shared().state.lock().unwrap();
                    let start_capture = !st.running;
                    if start_capture {
                        st.capturing = CaptureMode::Toggle;
                        st.status_note = None;
                    }
                    drop(st);
                    if start_capture {
                        set_capture_hooks(true);
                    }
                    refresh_ui(hwnd);
                }
                (ID_BTN_ACTION, 0) => {
                    let mut st = shared().state.lock().unwrap();
                    let start_capture = !st.running;
                    if start_capture {
                        st.capturing = CaptureMode::Action;
                        st.status_note = None;
                    }
                    drop(st);
                    if start_capture {
                        set_capture_hooks(true);
                    }
                    refresh_ui(hwnd);
                }
                (ID_BTN_CPS_DEC, 0) | (ID_BTN_CPS_INC, 0) => {
                    read_and_clamp_cps(hwnd, true);
                    let new_cps = {
                        let mut st = shared().state.lock().unwrap();
                        if !st.running {
                            let delta = if id == ID_BTN_CPS_INC { 1 } else { -1 };
                            st.cps = clamp_cps((st.cps as i32 + delta).max(0) as u32);
                        }
                        st.cps
                    };
                    set_ctrl_text(hwnd, ID_EDIT_CPS, &new_cps.to_string());
                }
                (ID_BTN_SAVE, 0) => {
                    read_and_clamp_cps(hwnd, true);
                    let mut st = shared().state.lock().unwrap();
                    if !st.running {
                        st.status_note = Some(match save_config(st.toggle_vk, st.action_vk, st.cps) {
                            Ok(()) => "Saved as default",
                            Err(err) => err,
                        });
                    }
                    drop(st);
                    refresh_ui(hwnd);
                }
                (ID_EDIT_CPS, 0x0300) => {
                    // EN_CHANGE
                    read_and_clamp_cps(hwnd, false);
                }
                (ID_EDIT_CPS, 0x0200) => {
                    // EN_KILLFOCUS
                    read_and_clamp_cps(hwnd, true);
                }
                _ => {}
            }
            0
        }
        WM_APP_UPDATE_UI => {
            if shared().state.lock().unwrap().capturing == CaptureMode::None {
                set_capture_hooks(false);
            }
            read_and_clamp_cps(hwnd, true);
            refresh_ui(hwnd);
            0
        }
        0x0002 => {
            // WM_DESTROY
            set_capture_hooks(false);
            QUITTING.store(true, Ordering::SeqCst);
            {
                let mut st = shared().state.lock().unwrap();
                st.running = false;
                shared().cv.notify_all();
            }
            for obj in [UI_FONT, BOLD_FONT, BG_BRUSH, WELL_BRUSH, PRESS_BRUSH, BORDER_PEN, BLUE_PEN, AMBER_PEN] {
                if obj != 0 {
                    DeleteObject(obj);
                }
            }
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

fn spawn_worker() {
    std::thread::spawn(|| {
        let sh = shared();
        let mut timer_active = false;
        let mut next_tick: Option<Instant> = None;
        loop {
            let (action_vk, cps) = {
                let mut st = sh.state.lock().unwrap();
                while !st.running && !QUITTING.load(Ordering::SeqCst) {
                    if timer_active {
                        unsafe { timeEndPeriod(1) };
                        timer_active = false;
                    }
                    next_tick = None;
                    st = sh.cv.wait(st).unwrap();
                }
                if QUITTING.load(Ordering::SeqCst) {
                    break;
                }
                (st.action_vk, st.cps)
            };

            if !timer_active {
                unsafe { timeBeginPeriod(1) };
                timer_active = true;
            }

            send_action(action_vk);
            let target = Duration::from_micros(interval_us(cps));
            let now = Instant::now();
            let deadline = match next_tick {
                Some(t) if t + target > now => t + target,
                _ => now + target,
            };
            next_tick = Some(deadline);
            if deadline > now {
                let rem = deadline - now;
                // Sleep coarse ms, spin-wait final <1ms so 10-100 CPS stays exact without high CPU.
                if rem > Duration::from_millis(1) {
                    std::thread::sleep(rem - Duration::from_millis(1));
                }
                while Instant::now() < deadline {
                    std::hint::spin_loop();
                }
            }
        }
        if timer_active {
            unsafe { timeEndPeriod(1) };
        }
    });
}

fn spawn_toggle_watcher() {
    std::thread::spawn(|| {
        let sh = shared();
        let mut was_down = false;
        while !QUITTING.load(Ordering::SeqCst) {
            let (toggle_vk, capturing) = {
                let st = sh.state.lock().unwrap();
                (st.toggle_vk, st.capturing)
            };
            if capturing != CaptureMode::None {
                was_down = false;
            } else {
                let is_down = unsafe { GetAsyncKeyState(toggle_vk as i32) } < 0;
                if is_down && !was_down {
                    let mut st = sh.state.lock().unwrap();
                    if st.capturing == CaptureMode::None {
                        st.running = !st.running;
                        st.status_note = None;
                        let hwnd = st.hwnd;
                        sh.cv.notify_all();
                        drop(st);
                        if hwnd != 0 {
                            unsafe { PostMessageW(hwnd, WM_APP_UPDATE_UI, 0, 0) };
                        }
                    }
                }
                was_down = is_down;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    });
}

fn main() {
    spawn_worker();
    spawn_toggle_watcher();

    unsafe {
        let inst = GetModuleHandleW(null());
        let cls_name = wide("AutoClickerWnd");
        let wc = WNDCLASSW {
            style: 0,
            lpfn_wnd_proc: Some(wnd_proc),
            cb_cls_extra: 0,
            cb_wnd_extra: 0,
            h_instance: inst,
            h_icon: LoadIconW(inst, 1 as *const u16),
            h_cursor: LoadCursorW(0, 32512 as *const u16), // IDC_ARROW
            h_br_background: 0,
            lpsz_menu_name: null(),
            lpsz_class_name: cls_name.as_ptr(),
        };
        RegisterClassW(&wc);

        let title = wide("AutoClicker");
        let hwnd = CreateWindowExW(
            0x00000008, // WS_EX_TOPMOST
            cls_name.as_ptr(),
            title.as_ptr(),
            0x10CA0000, // WS_VISIBLE | WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX
            200,
            200,
            376,
            288,
            0,
            0,
            inst,
            null(),
        );
        shared().state.lock().unwrap().hwnd = hwnd;

        let mut msg: MSG = zeroed();
        while GetMessageW(&mut msg, 0, 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cps_is_clamped_between_5_and_100() {
        assert_eq!(clamp_cps(0), 5);
        assert_eq!(clamp_cps(4), 5);
        assert_eq!(clamp_cps(5), 5);
        assert_eq!(clamp_cps(42), 42);
        assert_eq!(clamp_cps(100), 100);
        assert_eq!(clamp_cps(250), 100);
    }

    #[test]
    fn interval_matches_cps() {
        assert_eq!(interval_us(5), 200_000);
        assert_eq!(interval_us(100), 10_000);
    }

    #[test]
    fn toggle_and_action_cannot_match() {
        assert!(validate_keys(0x75, 0x75).is_err());
        assert!(validate_keys(0x01, 0x01).is_err());
        assert!(validate_keys(0x01, 0x02).is_err());
        assert!(validate_keys(0, 0x01).is_err());
        assert!(validate_keys(0x75, 0x01).is_ok());
    }

    #[test]
    fn mouse_and_function_key_names() {
        assert_eq!(vk_name(0x01), "Left Mouse");
        assert_eq!(vk_name(0x02), "Right Mouse");
        assert_eq!(vk_name(0x75), "F6");
    }

    #[test]
    fn config_roundtrip_and_validation() {
        let s = format_config(0x65, 0x02, 25);
        assert_eq!(parse_config(&s), Some((0x65, 0x02, 25)));
        assert_eq!(parse_config("117,1,200"), Some((117, 1, 100)));
        assert_eq!(parse_config("117,117,10"), None);
        assert_eq!(parse_config("bad"), None);
    }
}
