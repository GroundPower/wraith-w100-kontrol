// Windows'ta ön plandaki pencerenin, açık uygulamaların ve çalışan işlemlerin .exe adlarını okuma modülü
// Oyunun/uygulamanın belleğine DOKUNMAZ; sadece standart Windows pencere ve işlem listesini sorar.

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::ptr::null_mut;

const TH32CS_SNAPPROCESS: u32 = 0x0000_0002;
const INVALID_HANDLE_VALUE: *mut c_void = -1isize as *mut c_void;
const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;

#[repr(C)]
struct ProcessEntry32W {
    dw_size: u32,
    cnt_usage: u32,
    th32_process_id: u32,
    th32_default_heap_id: usize,
    th32_module_id: u32,
    cnt_threads: u32,
    th32_parent_process_id: u32,
    pc_pri_class_base: i32,
    dw_flags: u32,
    sz_exe_file: [u16; 260],
}

#[repr(C)]
struct OpenFileNameW {
    l_struct_size: u32,
    hwnd_owner: *mut c_void,
    h_instance: *mut c_void,
    lpstr_filter: *const u16,
    lpstr_custom_filter: *mut u16,
    n_max_cust_filter: u32,
    n_filter_index: u32,
    lpstr_file: *mut u16,
    n_max_file: u32,
    lpstr_file_title: *mut u16,
    n_max_file_title: u32,
    lpstr_initial_dir: *const u16,
    lpstr_title: *const u16,
    flags: u32,
    n_file_offset: u16,
    n_file_extension: u16,
    lpstr_def_ext: *const u16,
    l_cust_data: isize,
    lpfn_hook: *mut c_void,
    lp_template_name: *const u16,
    pv_reserved: *mut c_void,
    dw_reserved: u32,
    flags_ex: u32,
}

#[link(name = "kernel32")]
extern "system" {
    fn CreateToolhelp32Snapshot(dw_flags: u32, th32_process_id: u32) -> *mut c_void;
    fn Process32FirstW(h_snapshot: *mut c_void, lppe: *mut ProcessEntry32W) -> i32;
    fn Process32NextW(h_snapshot: *mut c_void, lppe: *mut ProcessEntry32W) -> i32;
    fn OpenProcess(dw_desired_access: u32, b_inherit_handle: i32, dw_process_id: u32) -> *mut c_void;
    fn QueryFullProcessImageNameW(
        h_process: *mut c_void,
        dw_flags: u32,
        lp_exe_name: *mut u16,
        lpdw_size: *mut u32,
    ) -> i32;
    fn CloseHandle(h_object: *mut c_void) -> i32;
}

#[link(name = "user32")]
extern "system" {
    fn GetForegroundWindow() -> *mut c_void;
    fn GetWindowThreadProcessId(hwnd: *mut c_void, lpdw_process_id: *mut u32) -> u32;
    fn EnumWindows(lp_enum_func: unsafe extern "system" fn(*mut c_void, isize) -> i32, l_param: isize) -> i32;
    fn IsWindowVisible(hwnd: *mut c_void) -> i32;
    fn GetWindowTextW(hwnd: *mut c_void, lp_string: *mut u16, n_max_count: i32) -> i32;
    fn GetAsyncKeyState(v_key: i32) -> i16;
}

/// Alt veya Win tusu basiliysa (Alt+Tab / Win+Tab pencere degistirme ortasinda) true doner.
/// Klavye profil degisiminde USB matrisini kisa sure tazeledigi icin Alt+Tab ortasinda
/// profil degistirmeyi engellemek adina kullanilir.
pub fn is_window_switch_key_held() -> bool {
    unsafe {
        let alt = (GetAsyncKeyState(0x12) as u16 & 0x8000) != 0;  // VK_MENU (Alt)
        let lwin = (GetAsyncKeyState(0x5B) as u16 & 0x8000) != 0; // VK_LWIN
        let rwin = (GetAsyncKeyState(0x5C) as u16 & 0x8000) != 0; // VK_RWIN
        alt || lwin || rwin
    }
}

#[link(name = "comdlg32")]
extern "system" {
    fn GetOpenFileNameW(lpofn: *mut OpenFileNameW) -> i32;
}

fn pid_to_exe(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let mut buf = [0u16; 512];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len);
        CloseHandle(h);
        if ok == 0 || len == 0 {
            return None;
        }
        let full = String::from_utf16_lossy(&buf[..len as usize]);
        full.rsplit(&['\\', '/'][..])
            .next()
            .map(|s| s.to_ascii_lowercase())
    }
}

/// O an çalışan bütün işlemlerin küçük harfli `.exe` adlarını döndürür.
pub fn list_running_exes() -> HashSet<String> {
    let mut set = HashSet::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE || snap.is_null() {
            return set;
        }
        let mut entry: ProcessEntry32W = zeroed();
        entry.dw_size = size_of::<ProcessEntry32W>() as u32;
        if Process32FirstW(snap, &mut entry) != 0 {
            loop {
                let len = entry
                    .sz_exe_file
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.sz_exe_file.len());
                if len > 0 {
                    let name = String::from_utf16_lossy(&entry.sz_exe_file[..len]).to_ascii_lowercase();
                    set.insert(name);
                }
                if Process32NextW(snap, &mut entry) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snap);
    }
    set
}

/// Şu an ön planda (aktif) olan pencerenin küçük harfli `.exe` adını döndürür.
pub fn foreground_exe() -> Option<String> {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() {
            return None;
        }
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        pid_to_exe(pid)
    }
}

unsafe extern "system" fn enum_win_cb(hwnd: *mut c_void, lparam: isize) -> i32 {
    if IsWindowVisible(hwnd) == 0 {
        return 1;
    }
    let mut title_buf = [0u16; 256];
    let tlen = GetWindowTextW(hwnd, title_buf.as_mut_ptr(), title_buf.len() as i32);
    if tlen <= 0 {
        return 1;
    }
    let title = String::from_utf16_lossy(&title_buf[..tlen as usize]).trim().to_string();
    if title.is_empty() {
        return 1;
    }
    let mut pid: u32 = 0;
    GetWindowThreadProcessId(hwnd, &mut pid);
    if let Some(exe) = pid_to_exe(pid) {
        if exe != "textinputhost.exe" && exe != "applicationframehost.exe" && exe != "wraith-profil.exe" {
            let map = &mut *(lparam as *mut HashMap<String, String>);
            map.entry(exe).or_insert(title);
        }
    }
    1
}

/// Ekranda görünür penceresi olan uygulamaları (exe_adi, pencere_basligi) olarak döndürür.
pub fn list_open_windows() -> Vec<(String, String)> {
    let mut map: HashMap<String, String> = HashMap::new();
    unsafe {
        EnumWindows(enum_win_cb, &mut map as *mut HashMap<String, String> as isize);
    }
    let mut list: Vec<(String, String)> = map.into_iter().collect();
    list.sort_by(|a, b| a.1.to_ascii_lowercase().cmp(&b.1.to_ascii_lowercase()));
    list
}

/// Kullanıcı arayüzden "Dosyadan .exe Seç" butonuna tıkladığında Windows dosya seçicisini açar.
pub fn browse_exe_file() -> Option<String> {
    unsafe {
        let mut file_buf = [0u16; 520];
        let filter: Vec<u16> = "Uygulamalar (*.exe)\0*.exe\0Tüm Dosyalar (*.*)\0*.*\0\0"
            .encode_utf16()
            .collect();
        let title: Vec<u16> = "Profil atanacak programı (.exe) seç\0".encode_utf16().collect();
        let mut ofn: OpenFileNameW = zeroed();
        ofn.l_struct_size = size_of::<OpenFileNameW>() as u32;
        ofn.hwnd_owner = null_mut();
        ofn.lpstr_filter = filter.as_ptr();
        ofn.n_filter_index = 1;
        ofn.lpstr_file = file_buf.as_mut_ptr();
        ofn.n_max_file = file_buf.len() as u32;
        ofn.lpstr_title = title.as_ptr();
        // OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR
        ofn.flags = 0x0000_1000 | 0x0000_0800 | 0x0000_0008;
        if GetOpenFileNameW(&mut ofn) != 0 {
            let len = file_buf.iter().position(|&c| c == 0).unwrap_or(file_buf.len());
            let full = String::from_utf16_lossy(&file_buf[..len]);
            full.rsplit(&['\\', '/'][..])
                .next()
                .map(|s| s.to_ascii_lowercase())
                .filter(|s| !s.is_empty())
        } else {
            None
        }
    }
}
