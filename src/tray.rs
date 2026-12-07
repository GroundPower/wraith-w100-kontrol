// Windows sistem tepsisi (tray), dinamik renkli profil rozeti (1/2/3/4/?),
// Turkce sag tik menusu, Kontrol Merkezi penceresi acma ve Windows baslangici.

use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::aurora;
use crate::config::{config_path, Config, SwitchMode};
use crate::hid;
use crate::updater;

pub const WM_APP_TRAY: u32 = 0x8000 + 1;
pub const WM_APP_UPDATE_UI: u32 = 0x8000 + 2;
pub const WM_APP_OPEN_UI: u32 = 0x8000 + 3;
pub const WM_APP_EXIT_APP: u32 = 0x8000 + 4;

const WM_DESTROY: u32 = 0x0002;
const WM_COMMAND: u32 = 0x0111;
const WM_RBUTTONUP: u32 = 0x0205;
const WM_LBUTTONDBLCLK: u32 = 0x0203;
const WM_CONTEXTMENU: u32 = 0x007B;

const NIM_ADD: u32 = 0x0000_0000;
const NIM_MODIFY: u32 = 0x0000_0001;
const NIM_DELETE: u32 = 0x0000_0002;
const NIF_MESSAGE: u32 = 0x0000_0001;
const NIF_ICON: u32 = 0x0000_0002;
const NIF_TIP: u32 = 0x0000_0004;

const MF_STRING: u32 = 0x0000_0000;
const MF_GRAYED: u32 = 0x0000_0001;
const MF_CHECKED: u32 = 0x0000_0008;
const MF_SEPARATOR: u32 = 0x0000_0800;

const TPM_RIGHTBUTTON: u32 = 0x0002;
const TPM_BOTTOMALIGN: u32 = 0x0020;

const ID_OPEN_UI: usize = 1000;
const ID_AUTO: usize = 1001;
const ID_MODE_RUNNING: usize = 1002;
const ID_MODE_FOREGROUND: usize = 1003;
const ID_AURORA: usize = 1004;
const ID_PROF_1: usize = 1011;
const ID_PROF_2: usize = 1012;
const ID_PROF_3: usize = 1013;
const ID_PROF_4: usize = 1014;
const ID_OPEN_CFG: usize = 1020;
const ID_RELOAD_CFG: usize = 1021;
const ID_STARTUP: usize = 1022;
const ID_UPDATE: usize = 1023;
const ID_EXIT: usize = 1099;

const HKEY_CURRENT_USER: isize = 0x8000_0001u32 as isize;
const KEY_READ: u32 = 0x20019;
const KEY_WRITE: u32 = 0x20006;
const REG_SZ: u32 = 1;

pub struct AppState {
    pub cfg: Config,
    pub active_profile: Option<u8>,
    pub active_reason: String,
    pub last_auto_target: Option<u8>,
    pub manual_override: bool,
    pub running: bool,
    pub server_port: u16,
}

#[repr(C)]
struct WndClassW {
    style: u32,
    lpfn_wnd_proc: unsafe extern "system" fn(*mut c_void, u32, usize, isize) -> isize,
    cb_cls_extra: i32,
    cb_wnd_extra: i32,
    h_instance: *mut c_void,
    h_icon: *mut c_void,
    h_cursor: *mut c_void,
    hbr_background: *mut c_void,
    lpsz_menu_name: *const u16,
    lpsz_class_name: *const u16,
}

#[repr(C)]
struct Msg {
    hwnd: *mut c_void,
    message: u32,
    w_param: usize,
    l_param: isize,
    time: u32,
    pt_x: i32,
    pt_y: i32,
}

#[repr(C)]
struct Point {
    x: i32,
    y: i32,
}

#[repr(C)]
struct NotifyIconDataW {
    cb_size: u32,
    h_wnd: *mut c_void,
    u_id: u32,
    u_flags: u32,
    u_callback_message: u32,
    h_icon: *mut c_void,
    sz_tip: [u16; 128],
    dw_state: u32,
    dw_state_mask: u32,
    sz_info: [u16; 256],
    u_timeout_or_version: u32,
    sz_info_title: [u16; 64],
    dw_info_flags: u32,
    guid_item: [u8; 16],
    h_balloon_icon: *mut c_void,
}

#[repr(C)]
struct BitmapInfoHeader {
    bi_size: u32,
    bi_width: i32,
    bi_height: i32,
    bi_planes: u16,
    bi_bit_count: u16,
    bi_compression: u32,
    bi_size_image: u32,
    bi_x_pels_per_meter: i32,
    bi_y_pels_per_meter: i32,
    bi_clr_used: u32,
    bi_clr_important: u32,
}

#[repr(C)]
struct IconInfo {
    f_icon: i32,
    x_hotspot: u32,
    y_hotspot: u32,
    hbm_mask: *mut c_void,
    hbm_color: *mut c_void,
}

#[link(name = "kernel32")]
extern "system" {
    fn GetModuleHandleW(lp_module_name: *const u16) -> *mut c_void;
}

#[link(name = "user32")]
extern "system" {
    fn RegisterClassW(lp_wnd_class: *const WndClassW) -> u16;
    fn CreateWindowExW(
        dw_ex_style: u32,
        lp_class_name: *const u16,
        lp_window_name: *const u16,
        dw_style: u32,
        x: i32,
        y: i32,
        n_width: i32,
        n_height: i32,
        h_wnd_parent: *mut c_void,
        h_menu: *mut c_void,
        h_instance: *mut c_void,
        lp_param: *mut c_void,
    ) -> *mut c_void;
    pub fn FindWindowW(lp_class_name: *const u16, lp_window_name: *const u16) -> *mut c_void;
    fn DefWindowProcW(hwnd: *mut c_void, msg: u32, wparam: usize, lparam: isize) -> isize;
    fn GetMessageW(lp_msg: *mut Msg, hwnd: *mut c_void, w_msg_filter_min: u32, w_msg_filter_max: u32) -> i32;
    fn TranslateMessage(lp_msg: *const Msg) -> i32;
    fn DispatchMessageW(lp_msg: *const Msg) -> isize;
    fn PostQuitMessage(n_exit_code: i32);
    pub fn PostMessageW(hwnd: *mut c_void, msg: u32, wparam: usize, lparam: isize) -> i32;
    fn CreatePopupMenu() -> *mut c_void;
    fn AppendMenuW(h_menu: *mut c_void, u_flags: u32, u_id_new_item: usize, lp_new_item: *const u16) -> i32;
    fn TrackPopupMenu(
        h_menu: *mut c_void,
        u_flags: u32,
        x: i32,
        y: i32,
        n_reserved: i32,
        hwnd: *mut c_void,
        prc_rect: *const c_void,
    ) -> i32;
    fn DestroyMenu(h_menu: *mut c_void) -> i32;
    fn GetCursorPos(lp_point: *mut Point) -> i32;
    fn SetForegroundWindow(hwnd: *mut c_void) -> i32;
    fn BringWindowToTop(hwnd: *mut c_void) -> i32;
    fn ShowWindow(hwnd: *mut c_void, n_cmd_show: i32) -> i32;
    fn IsIconic(hwnd: *mut c_void) -> i32;
    fn IsWindowVisible(hwnd: *mut c_void) -> i32;
    fn EnumWindows(
        lp_enum_func: unsafe extern "system" fn(*mut c_void, isize) -> i32,
        l_param: isize,
    ) -> i32;
    fn GetWindowTextW(hwnd: *mut c_void, lp_string: *mut u16, n_max_count: i32) -> i32;
    fn DestroyWindow(hwnd: *mut c_void) -> i32;
    fn DestroyIcon(h_icon: *mut c_void) -> i32;
    fn CreateIconIndirect(piconinfo: *const IconInfo) -> *mut c_void;
    fn GetDC(hwnd: *mut c_void) -> *mut c_void;
    fn ReleaseDC(hwnd: *mut c_void, hdc: *mut c_void) -> i32;
    fn RegisterWindowMessageW(lp_string: *const u16) -> u32;
    fn SetWindowLongPtrW(hwnd: *mut c_void, n_index: i32, dw_new_long: isize) -> isize;
    fn GetWindowLongPtrW(hwnd: *mut c_void, n_index: i32) -> isize;
}

#[link(name = "shell32")]
extern "system" {
    fn Shell_NotifyIconW(dw_message: u32, lp_data: *mut NotifyIconDataW) -> i32;
    fn ShellExecuteW(
        hwnd: *mut c_void,
        lp_operation: *const u16,
        lp_file: *const u16,
        lp_parameters: *const u16,
        lp_directory: *const u16,
        n_show_cmd: i32,
    ) -> isize;
}

#[link(name = "gdi32")]
extern "system" {
    fn CreateDIBSection(
        hdc: *mut c_void,
        pbmi: *const BitmapInfoHeader,
        usage: u32,
        ppv_bits: *mut *mut c_void,
        h_section: *mut c_void,
        offset: u32,
    ) -> *mut c_void;
    fn CreateBitmap(
        n_width: i32,
        n_height: i32,
        n_planes: u32,
        n_bit_count: u32,
        lp_bits: *const c_void,
    ) -> *mut c_void;
    fn DeleteObject(ho: *mut c_void) -> i32;
}

#[link(name = "advapi32")]
extern "system" {
    fn RegOpenKeyExW(
        h_key: isize,
        lp_sub_key: *const u16,
        ul_options: u32,
        sam_desired: u32,
        phk_result: *mut isize,
    ) -> i32;
    fn RegQueryValueExW(
        h_key: isize,
        lp_value_name: *const u16,
        lp_reserved: *mut u32,
        lp_type: *mut u32,
        lp_data: *mut u8,
        lpcb_data: *mut u32,
    ) -> i32;
    fn RegSetValueExW(
        h_key: isize,
        lp_value_name: *const u16,
        reserved: u32,
        dw_type: u32,
        lp_data: *const u8,
        cb_data: u32,
    ) -> i32;
    fn RegDeleteValueW(h_key: isize, lp_value_name: *const u16) -> i32;
    fn RegCloseKey(h_key: isize) -> i32;
}

pub fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub const TRAY_CLASS_NAME: &str = "WraithW100ProfilTrayClass";
const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const RUN_VAL: &str = "WraithW100Profil";

pub fn is_startup_enabled() -> bool {
    startup_command().is_some()
}

pub fn startup_command() -> Option<String> {
    unsafe {
        let mut hkey: isize = 0;
        let sub = to_wide(RUN_KEY);
        if RegOpenKeyExW(HKEY_CURRENT_USER, sub.as_ptr(), 0, KEY_READ, &mut hkey) != 0 {
            return None;
        }
        let val = to_wide(RUN_VAL);
        let mut typ: u32 = 0;
        let mut size: u32 = 0;
        let rc = RegQueryValueExW(hkey, val.as_ptr(), null_mut(), &mut typ, null_mut(), &mut size);
        if rc != 0 || size <= 2 {
            RegCloseKey(hkey);
            return None;
        }
        let mut buf = vec![0u8; size as usize];
        let rc2 = RegQueryValueExW(hkey, val.as_ptr(), null_mut(), &mut typ, buf.as_mut_ptr(), &mut size);
        RegCloseKey(hkey);
        if rc2 != 0 {
            return None;
        }
        let u16s: Vec<u16> = buf
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .take_while(|&c| c != 0)
            .collect();
        let s = String::from_utf16_lossy(&u16s).trim().to_string();
        if s.is_empty() { None } else { Some(s) }
    }
}

pub fn set_startup_mode(enable: bool, open_window: bool) {
    unsafe {
        let mut hkey: isize = 0;
        let sub = to_wide(RUN_KEY);
        if RegOpenKeyExW(HKEY_CURRENT_USER, sub.as_ptr(), 0, KEY_WRITE, &mut hkey) != 0 {
            return;
        }
        let val = to_wide(RUN_VAL);
        if !enable {
            let _ = RegDeleteValueW(hkey, val.as_ptr());
        } else if let Ok(exe) = std::env::current_exe() {
            let cmd = if open_window {
                format!("\"{}\"", exe.display())
            } else {
                format!("\"{}\" --tepsi", exe.display())
            };
            let wcmd = to_wide(&cmd);
            let bytes = std::slice::from_raw_parts(wcmd.as_ptr() as *const u8, wcmd.len() * 2);
            let _ = RegSetValueExW(hkey, val.as_ptr(), 0, REG_SZ, bytes.as_ptr(), bytes.len() as u32);
        }
        RegCloseKey(hkey);
    }
}

pub fn create_shortcut(start_menu: bool) -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = exe.parent().map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
    let exe_str = exe.to_string_lossy().to_string().replace('\'', "''");
    let dir_str = dir.replace('\'', "''");
    let target_expr = if start_menu {
        r#"[Environment]::GetFolderPath('Programs') + '\Wraith W100 Kontrol Merkezi.lnk'"#
    } else {
        r#"[Environment]::GetFolderPath('Desktop') + '\Wraith W100 Kontrol Merkezi.lnk'"#
    };
    let ps = format!(
        "$lnk = {}; $ws = New-Object -ComObject WScript.Shell; $s = $ws.CreateShortcut($lnk); $s.TargetPath = '{}'; $s.WorkingDirectory = '{}'; $s.Description = 'Wraith W100 Kontrol Merkezi'; $s.Save(); Write-Output $lnk",
        target_expr, exe_str, dir_str
    );
    let out = Command::new("powershell.exe")
        .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &ps])
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .output()
        .map_err(|e| format!("Kısayol oluşturulamadı: {}", e))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

pub fn open_app_folder() {
    if let Ok(mut exe) = std::env::current_exe() {
        exe.pop();
        unsafe {
            let op = to_wide("open");
            let p = to_wide(&exe.to_string_lossy());
            ShellExecuteW(null_mut(), op.as_ptr(), p.as_ptr(), null(), null(), 1);
        }
    }
}

static LAST_UI_SPAWN_MS: AtomicU64 = AtomicU64::new(0);

unsafe extern "system" fn find_cc_window_cb(hwnd: *mut c_void, l_param: isize) -> i32 {
    if IsWindowVisible(hwnd) == 0 {
        return 1;
    }
    let mut buf = [0u16; 256];
    let len = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
    if len <= 0 {
        return 1;
    }
    let title = String::from_utf16_lossy(&buf[..len as usize]);
    if title.contains("Wraith W100 Kontrol Merkezi") {
        let out = &mut *(l_param as *mut usize);
        *out = hwnd as usize;
        return 0; // bulundu, taramayi durdur
    }
    1
}

/// Zaten acik bir "Wraith W100 Kontrol Merkezi" penceresi varsa onu one getirir (kucultulmusse acar) ve true doner.
fn focus_existing_control_center() -> bool {
    unsafe {
        let mut found: usize = 0;
        EnumWindows(find_cc_window_cb, &mut found as *mut usize as isize);
        if found != 0 {
            let hwnd = found as *mut c_void;
            if IsIconic(hwnd) != 0 {
                ShowWindow(hwnd, 9); // SW_RESTORE
            } else {
                ShowWindow(hwnd, 5); // SW_SHOW
            }
            BringWindowToTop(hwnd);
            SetForegroundWindow(hwnd);
            return true;
        }
    }
    false
}

/// Kontrol Merkezi arayuzunu cercevesiz uygulama penceresi olarak acar.
/// Zaten aciksa ikinci bir pencere acmak yerine mevcut pencereyi one getirir.
pub fn open_control_center(port: u16) {
    if port == 0 {
        return;
    }
    if focus_existing_control_center() {
        return;
    }

    // Pencere henuz yuklenirken ardarda tiklamalarda cift pencere acilmasini onle (1.5 sn koruma)
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let prev = LAST_UI_SPAWN_MS.load(Ordering::SeqCst);
    if now_ms.saturating_sub(prev) < 1500 {
        return;
    }
    LAST_UI_SPAWN_MS.store(now_ms, Ordering::SeqCst);

    let url = format!("http://127.0.0.1:{}", port);
    let app_arg = format!("--app={}", url);

    let candidates = [
        r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\Google\Chrome\Application\chrome.exe",
        r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
    ];

    for bin in candidates {
        if Path::new(bin).exists() {
            if Command::new(bin)
                .arg(&app_arg)
                .arg("--window-size=1240,830")
                .spawn()
                .is_ok()
            {
                return;
            }
        }
    }

    unsafe {
        let op = to_wide("open");
        let wurl = to_wide(&url);
        ShellExecuteW(null_mut(), op.as_ptr(), wurl.as_ptr(), null(), null(), 1);
    }
}

struct WindowCtx {
    state: Arc<Mutex<AppState>>,
    taskbar_created_msg: u32,
    current_icon: *mut c_void,
}

fn create_badge_icon(profile: Option<u8>, auto_enabled: bool) -> *mut c_void {
    const W: i32 = 32;
    const H: i32 = 32;

    let (r, g, b): (u8, u8, u8) = match profile {
        Some(1) => (48, 130, 246),
        Some(2) => (239, 68, 68),
        Some(3) => (168, 85, 247),
        Some(4) => (34, 197, 94),
        _ => (107, 114, 128),
    };

    let glyph: [u8; 7] = match profile {
        Some(1) => [0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        Some(2) => [0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111],
        Some(3) => [0b01110, 0b10001, 0b00001, 0b00110, 0b00001, 0b10001, 0b01110],
        Some(4) => [0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010],
        _ => [0b01110, 0b10001, 0b00010, 0b00100, 0b00100, 0b00000, 0b00100],
    };

    unsafe {
        let mut bi: BitmapInfoHeader = zeroed();
        bi.bi_size = size_of::<BitmapInfoHeader>() as u32;
        bi.bi_width = W;
        bi.bi_height = -H;
        bi.bi_planes = 1;
        bi.bi_bit_count = 32;

        let hdc = GetDC(null_mut());
        let mut bits: *mut c_void = null_mut();
        let hbm_color = CreateDIBSection(hdc, &bi, 0, &mut bits, null_mut(), 0);
        ReleaseDC(null_mut(), hdc);

        if hbm_color.is_null() || bits.is_null() {
            return null_mut();
        }

        let pixels = std::slice::from_raw_parts_mut(bits as *mut u8, (W * H * 4) as usize);
        let cx = 15.5f32;
        let cy = 15.5f32;

        for y in 0..H {
            for x in 0..W {
                let dx = x as f32 - cx;
                let dy = y as f32 - cy;
                let dist = (dx * dx + dy * dy).sqrt();
                let idx = ((y * W + x) * 4) as usize;
                if dist <= 14.5 {
                    let alpha = if dist > 13.5 {
                        ((14.5 - dist).clamp(0.0, 1.0) * 255.0) as u8
                    } else {
                        255
                    };
                    let (pr, pg, pb) = if !auto_enabled && dist > 11.5 { (30, 32, 40) } else { (r, g, b) };
                    pixels[idx] = pb;
                    pixels[idx + 1] = pg;
                    pixels[idx + 2] = pr;
                    pixels[idx + 3] = alpha;
                } else {
                    pixels[idx..idx + 4].fill(0);
                }
            }
        }

        let ox = 8;
        let oy = 6;
        for (row, &bits_row) in glyph.iter().enumerate() {
            for col in 0..5 {
                if (bits_row >> (4 - col)) & 1 == 1 {
                    for sy in 0..3 {
                        for sx in 0..3 {
                            let px = ox + col * 3 + sx;
                            let py = oy + row as i32 * 3 + sy;
                            if (0..W).contains(&px) && (0..H).contains(&py) {
                                let idx = ((py * W + px) * 4) as usize;
                                pixels[idx..idx + 4].fill(255);
                            }
                        }
                    }
                }
            }
        }

        let mask_bytes = [0u8; (W * H / 8) as usize];
        let hbm_mask = CreateBitmap(W, H, 1, 1, mask_bytes.as_ptr() as *const c_void);
        let ii = IconInfo { f_icon: 1, x_hotspot: 0, y_hotspot: 0, hbm_mask, hbm_color };
        let hicon = CreateIconIndirect(&ii);
        DeleteObject(hbm_color);
        DeleteObject(hbm_mask);
        hicon
    }
}

fn build_tooltip(st: &AppState) -> String {
    let prof = match st.active_profile {
        Some(p) => format!("Profil {}", p),
        None => "Bağlı değil".to_string(),
    };
    let auto = if st.cfg.otomatik {
        match st.cfg.mod_turu {
            SwitchMode::OyunAcikken => "Oto: Oyun Açıkken",
            SwitchMode::OnPlanda => "Oto: Ön Planda",
        }
    } else {
        "Manuel"
    };
    let aur = if aurora::is_running() { " | Aurora" } else { "" };
    format!("Wraith W100 | {} ({}) | {}{} (Çift tık: Ayarlar)", prof, st.active_reason, auto, aur)
}

unsafe fn update_tray(hwnd: *mut c_void, ctx: &mut WindowCtx, add: bool) {
    let (prof, auto, tip) = {
        let st = ctx.state.lock().unwrap();
        (st.active_profile, st.cfg.otomatik, build_tooltip(&st))
    };

    let new_icon = create_badge_icon(prof, auto);
    let mut nid: NotifyIconDataW = zeroed();
    nid.cb_size = size_of::<NotifyIconDataW>() as u32;
    nid.h_wnd = hwnd;
    nid.u_id = 1;
    nid.u_flags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    nid.u_callback_message = WM_APP_TRAY;
    nid.h_icon = new_icon;

    let wtip: Vec<u16> = tip.encode_utf16().take(127).collect();
    for (i, &c) in wtip.iter().enumerate() {
        nid.sz_tip[i] = c;
    }

    Shell_NotifyIconW(if add { NIM_ADD } else { NIM_MODIFY }, &mut nid);

    if !ctx.current_icon.is_null() {
        DestroyIcon(ctx.current_icon);
    }
    ctx.current_icon = new_icon;
}

unsafe fn remove_tray(hwnd: *mut c_void, ctx: &mut WindowCtx) {
    let mut nid: NotifyIconDataW = zeroed();
    nid.cb_size = size_of::<NotifyIconDataW>() as u32;
    nid.h_wnd = hwnd;
    nid.u_id = 1;
    Shell_NotifyIconW(NIM_DELETE, &mut nid);
    if !ctx.current_icon.is_null() {
        DestroyIcon(ctx.current_icon);
        ctx.current_icon = null_mut();
    }
}

unsafe fn show_menu(hwnd: *mut c_void, ctx: &WindowCtx) {
    let (prof, reason, auto, mode) = {
        let st = ctx.state.lock().unwrap();
        (st.active_profile, st.active_reason.clone(), st.cfg.otomatik, st.cfg.mod_turu)
    };
    let startup = is_startup_enabled();

    let hmenu = CreatePopupMenu();
    if hmenu.is_null() {
        return;
    }

    let status_txt = match prof {
        Some(p) => format!("Wraith W100 — Profil {} ({})", p, reason),
        None => "Wraith W100 — Klavye bulunamadı".to_string(),
    };
    let append = |flags: u32, id: usize, text: &str| {
        let w = to_wide(text);
        AppendMenuW(hmenu, flags, id, w.as_ptr());
    };

    append(MF_STRING | MF_GRAYED, 0, &status_txt);
    append(MF_STRING, ID_OPEN_UI, "Kontrol Merkezini Aç (Tüm Ayarlar)");
    append(
        MF_STRING | if aurora::is_running() { MF_CHECKED } else { 0 },
        ID_AURORA,
        "Aurora Canlı RGB Motoru (Aç/Kapa)",
    );
    AppendMenuW(hmenu, MF_SEPARATOR, 0, null());

    append(MF_STRING | if auto { MF_CHECKED } else { 0 }, ID_AUTO, "Otomatik Profil Geçişi");
    append(
        MF_STRING | if mode == SwitchMode::OyunAcikken { MF_CHECKED } else { 0 },
        ID_MODE_RUNNING,
        "  Mod: Oyun Açıkken (Önerilen)",
    );
    append(
        MF_STRING | if mode == SwitchMode::OnPlanda { MF_CHECKED } else { 0 },
        ID_MODE_FOREGROUND,
        "  Mod: Sadece Oyun Ön Plandayken (Alt+Tab)",
    );

    AppendMenuW(hmenu, MF_SEPARATOR, 0, null());
    append(MF_STRING | if prof == Some(1) { MF_CHECKED } else { 0 }, ID_PROF_1, "Profil 1'e Geç (Günlük)");
    append(MF_STRING | if prof == Some(2) { MF_CHECKED } else { 0 }, ID_PROF_2, "Profil 2'ye Geç (FPS / Oyun)");
    append(MF_STRING | if prof == Some(3) { MF_CHECKED } else { 0 }, ID_PROF_3, "Profil 3'e Geç");
    append(MF_STRING | if prof == Some(4) { MF_CHECKED } else { 0 }, ID_PROF_4, "Profil 4'e Geç");

    AppendMenuW(hmenu, MF_SEPARATOR, 0, null());
    append(MF_STRING, ID_OPEN_CFG, "Ayar Dosyasını Aç (ayarlar.ini)");
    append(MF_STRING, ID_RELOAD_CFG, "Ayarları Yeniden Yükle");
    append(MF_STRING | if startup { MF_CHECKED } else { 0 }, ID_STARTUP, "Windows Başlangıcında Çalıştır");
    let upd = updater::get_info();
    let upd_label = if upd.available {
        format!("✨ Güncelleme Hazır: v{} (Şimdi Kur)", upd.latest_version)
    } else {
        format!("Güncellemeleri Kontrol Et (v{})", updater::CURRENT_VERSION)
    };
    append(MF_STRING, ID_UPDATE, &upd_label);

    AppendMenuW(hmenu, MF_SEPARATOR, 0, null());
    append(MF_STRING, ID_EXIT, "Çıkış");

    let mut pt: Point = zeroed();
    GetCursorPos(&mut pt);
    SetForegroundWindow(hwnd);
    TrackPopupMenu(hmenu, TPM_RIGHTBUTTON | TPM_BOTTOMALIGN, pt.x, pt.y, 0, hwnd, null());
    DestroyMenu(hmenu);
}

unsafe fn handle_command(hwnd: *mut c_void, ctx: &mut WindowCtx, id: usize) {
    let cfg_file = config_path();
    match id {
        ID_OPEN_UI => {
            let port = ctx.state.lock().unwrap().server_port;
            open_control_center(port);
        }
        ID_AURORA => {
            if let Ok(on) = aurora::toggle() {
                let mut st = ctx.state.lock().unwrap();
                st.cfg.aurora.enabled = on;
                let _ = st.cfg.save(&cfg_file);
            }
            update_tray(hwnd, ctx, false);
        }
        ID_AUTO => {
            let mut st = ctx.state.lock().unwrap();
            st.cfg.otomatik = !st.cfg.otomatik;
            st.manual_override = false;
            st.last_auto_target = None;
            let _ = st.cfg.save(&cfg_file);
            drop(st);
            update_tray(hwnd, ctx, false);
        }
        ID_MODE_RUNNING => {
            let mut st = ctx.state.lock().unwrap();
            st.cfg.mod_turu = SwitchMode::OyunAcikken;
            st.manual_override = false;
            st.last_auto_target = None;
            let _ = st.cfg.save(&cfg_file);
            drop(st);
            update_tray(hwnd, ctx, false);
        }
        ID_MODE_FOREGROUND => {
            let mut st = ctx.state.lock().unwrap();
            st.cfg.mod_turu = SwitchMode::OnPlanda;
            st.manual_override = false;
            st.last_auto_target = None;
            let _ = st.cfg.save(&cfg_file);
            drop(st);
            update_tray(hwnd, ctx, false);
        }
        ID_PROF_1 | ID_PROF_2 | ID_PROF_3 | ID_PROF_4 => {
            let target = (id - ID_PROF_1 + 1) as u8;
            if hid::set_profile(target).is_ok() {
                let mut st = ctx.state.lock().unwrap();
                st.active_profile = Some(target);
                st.active_reason = "Manuel".to_string();
                st.manual_override = true;
            }
            update_tray(hwnd, ctx, false);
        }
        ID_OPEN_CFG => {
            if !cfg_file.exists() {
                let st = ctx.state.lock().unwrap();
                let _ = st.cfg.save(&cfg_file);
            }
            let op = to_wide("open");
            let file = to_wide(&cfg_file.to_string_lossy());
            ShellExecuteW(null_mut(), op.as_ptr(), file.as_ptr(), null(), null(), 1);
        }
        ID_RELOAD_CFG => {
            let new_cfg = Config::load_or_create(&cfg_file);
            let _ = aurora::set_config(new_cfg.aurora.clone());
            let mut st = ctx.state.lock().unwrap();
            st.cfg = new_cfg;
            st.manual_override = false;
            st.last_auto_target = None;
            drop(st);
            update_tray(hwnd, ctx, false);
        }
        ID_STARTUP => {
            let open_win = ctx.state.lock().unwrap().cfg.baslangic_pencere;
            set_startup_mode(!is_startup_enabled(), open_win);
        }
        ID_UPDATE => {
            let hwnd_num = hwnd as usize;
            let avail = updater::get_info().available;
            std::thread::spawn(move || {
                if avail {
                    if updater::install_update(false).is_ok() {
                        unsafe {
                            PostMessageW(hwnd_num as *mut c_void, WM_APP_EXIT_APP, 0, 0);
                        }
                    }
                } else {
                    let info = updater::check_now();
                    unsafe {
                        PostMessageW(hwnd_num as *mut c_void, WM_APP_UPDATE_UI, 0, 0);
                    }
                    if info.available {
                        let _ = info;
                    }
                }
            });
        }
        ID_EXIT => {
            aurora::stop();
            hid::stop_travel_test();
            {
                let mut st = ctx.state.lock().unwrap();
                st.running = false;
            }
            remove_tray(hwnd, ctx);
            DestroyWindow(hwnd);
        }
        _ => {}
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: *mut c_void,
    msg: u32,
    wparam: usize,
    lparam: isize,
) -> isize {
    let ptr = GetWindowLongPtrW(hwnd, -21) as *mut WindowCtx;
    if !ptr.is_null() {
        let ctx = &mut *ptr;
        if msg == ctx.taskbar_created_msg && msg != 0 {
            update_tray(hwnd, ctx, true);
            return 0;
        }
        match msg {
            WM_APP_TRAY => {
                let ev = (lparam & 0xFFFF) as u32;
                if ev == WM_RBUTTONUP || ev == WM_CONTEXTMENU {
                    show_menu(hwnd, ctx);
                } else if ev == WM_LBUTTONDBLCLK {
                    let port = ctx.state.lock().unwrap().server_port;
                    open_control_center(port);
                }
                return 0;
            }
            WM_APP_UPDATE_UI => {
                update_tray(hwnd, ctx, false);
                return 0;
            }
            WM_APP_OPEN_UI => {
                let port = ctx.state.lock().unwrap().server_port;
                open_control_center(port);
                return 0;
            }
            WM_APP_EXIT_APP => {
                aurora::stop();
                hid::stop_travel_test();
                {
                    let mut st = ctx.state.lock().unwrap();
                    st.running = false;
                }
                remove_tray(hwnd, ctx);
                DestroyWindow(hwnd);
                return 0;
            }
            WM_COMMAND => {
                handle_command(hwnd, ctx, wparam & 0xFFFF);
                return 0;
            }
            WM_DESTROY => {
                remove_tray(hwnd, ctx);
                PostQuitMessage(0);
                return 0;
            }
            _ => {}
        }
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

pub fn run_tray_loop(state: Arc<Mutex<AppState>>, on_ready: impl FnOnce(usize)) {
    unsafe {
        let hinst = GetModuleHandleW(null());
        let cls_name = to_wide(TRAY_CLASS_NAME);
        let wc = WndClassW {
            style: 0,
            lpfn_wnd_proc: wnd_proc,
            cb_cls_extra: 0,
            cb_wnd_extra: 0,
            h_instance: hinst,
            h_icon: null_mut(),
            h_cursor: null_mut(),
            hbr_background: null_mut(),
            lpsz_menu_name: null(),
            lpsz_class_name: cls_name.as_ptr(),
        };
        RegisterClassW(&wc);

        let win_title = to_wide("WraithW100Profil");
        let hwnd = CreateWindowExW(
            0,
            cls_name.as_ptr(),
            win_title.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            hinst,
            null_mut(),
        );
        if hwnd.is_null() {
            return;
        }

        let taskbar_msg = RegisterWindowMessageW(to_wide("TaskbarCreated").as_ptr());
        let mut ctx = Box::new(WindowCtx {
            state,
            taskbar_created_msg: taskbar_msg,
            current_icon: null_mut(),
        });
        let ctx_ptr = &mut *ctx as *mut WindowCtx;
        SetWindowLongPtrW(hwnd, -21, ctx_ptr as isize);

        update_tray(hwnd, &mut ctx, true);
        on_ready(hwnd as usize);

        let mut msg: Msg = zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        SetWindowLongPtrW(hwnd, -21, 0);
        drop(ctx);
    }
}
