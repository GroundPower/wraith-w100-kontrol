// Wraith W100 tam USB HID protokol motoru
// Cihaz: VID 0x2E3C, PID 0xC368, UsagePage 0xFF1B, Usage 0x91 (MI_02 ayar kanali)
// Tum paketler 64 bayttir (pkt[0] = 0x01 Report ID, pkt[1..64] = 63 bayt yuk).

use std::ffi::c_void;
use std::mem::{size_of, transmute, zeroed};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::layout::W100_KEYS;

pub const W100_VID: u16 = 0x2E3C;
pub const W100_PID: u16 = 0xC368;
pub const W100_USAGE_PAGE: u16 = 0xFF1B;
pub const W100_USAGE: u16 = 0x0091;

const INVALID_HANDLE_VALUE: *mut c_void = -1isize as *mut c_void;
const DIGCF_PRESENT: u32 = 0x0000_0002;
const DIGCF_DEVICEINTERFACE: u32 = 0x0000_0010;
const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const FILE_SHARE_READ: u32 = 0x0000_0001;
const FILE_SHARE_WRITE: u32 = 0x0000_0002;
const OPEN_EXISTING: u32 = 3;
const FILE_FLAG_OVERLAPPED: u32 = 0x4000_0000;
const WAIT_OBJECT_0: u32 = 0;

#[derive(Debug, Clone, Copy)]
pub struct KeyTrigger {
    pub index: u8,
    pub mode: u8,     // 0x00 = Normal, 0x0C = RT ortak, 0x0D = RT ayri press/release
    pub travel: u16,  // 0.01 mm birimi (150 = 1.50 mm)
    pub press: u16,   // 0.01 mm birimi
    pub release: u16, // 0.01 mm birimi
}

#[derive(Debug, Clone, Copy)]
pub struct LightState {
    pub mode: u8,
    pub brightness: u8, // 0..=4
    pub speed: u8,      // 0..=4
    pub fg_r: u8,
    pub fg_g: u8,
    pub fg_b: u8,
    pub bg_r: u8,
    pub bg_g: u8,
    pub bg_b: u8,
    pub direction: u8,  // 0..=5
    pub full_color: u8, // 0 veya 1
    pub power: u8,      // 0 = Acik, 1 = Kapali
}

impl Default for LightState {
    fn default() -> Self {
        Self {
            mode: 2,
            brightness: 4,
            speed: 3,
            fg_r: 59,
            fg_g: 130,
            fg_b: 246,
            bg_r: 0,
            bg_g: 0,
            bg_b: 0,
            direction: 0,
            full_color: 1,
            power: 0,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct SocdPair {
    pub enabled: bool,
    pub model: u8, // 0=Son basilan (Snap Tap), 1=Key1 oncelikli, 2=Key2 oncelikli, 3=Notr
    pub key1_hid: u8,
    pub key2_hid: u8,
}

#[derive(Debug, Clone)]
pub struct SocdState {
    pub power: bool,
    pub pairs: Vec<SocdPair>,
}

#[derive(Debug, Clone)]
pub struct DeviceSnapshot {
    pub profile: u8,
    pub poll_rate: u8, // 1, 2, 4, 8 (KHz)
    pub max_travel: u16,
    pub triggers: Vec<KeyTrigger>,
    pub deadband_top: Vec<u8>,    // 132 slot
    pub deadband_bottom: Vec<u8>, // 132 slot
    pub light: LightState,
    pub socd: SocdState,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct TravelLive {
    pub active: bool,
    pub key_index: u8,
    pub travel: u16, // 0.01 mm
    pub seq: u64,
}

static HID_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
fn hid_lock() -> &'static Mutex<()> {
    HID_LOCK.get_or_init(|| Mutex::new(()))
}

static LIVE_SESSION: OnceLock<Mutex<Option<HidSession>>> = OnceLock::new();
fn live_session() -> &'static Mutex<Option<HidSession>> {
    LIVE_SESSION.get_or_init(|| Mutex::new(None))
}

/// Diger HID komutlari acilmadan once canli akis handle'ini serbest birakir
/// (Aurora aciksa bir sonraki karede otomatik olarak yeniden acar).
fn release_live_session_unlocked() {
    if let Ok(mut g) = live_session().lock() {
        *g = None;
    }
}

static TRAVEL_STOP: AtomicBool = AtomicBool::new(false);
static TRAVEL_RUNNING: AtomicBool = AtomicBool::new(false);
static TRAVEL_LIVE: OnceLock<Arc<Mutex<TravelLive>>> = OnceLock::new();
static TRAVEL_LAST_PING: OnceLock<Mutex<Instant>> = OnceLock::new();

pub fn travel_live_state() -> TravelLive {
    if let Some(p) = TRAVEL_LAST_PING.get() {
        if let Ok(mut g) = p.lock() {
            *g = Instant::now();
        }
    }
    TRAVEL_LIVE
        .get_or_init(|| Arc::new(Mutex::new(TravelLive::default())))
        .lock()
        .map(|g| *g)
        .unwrap_or_default()
}

pub fn stop_travel_test() {
    TRAVEL_STOP.store(true, Ordering::SeqCst);
}

#[repr(C)]
#[derive(Copy, Clone)]
struct Guid {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
}

#[repr(C)]
struct SpDeviceInterfaceData {
    cb_size: u32,
    interface_class_guid: Guid,
    flags: u32,
    reserved: usize,
}

#[repr(C)]
struct HiddAttributes {
    size: u32,
    vendor_id: u16,
    product_id: u16,
    version_number: u16,
}

#[repr(C)]
struct HidpCaps {
    usage: u16,
    usage_page: u16,
    input_report_byte_length: u16,
    output_report_byte_length: u16,
    feature_report_byte_length: u16,
    reserved: [u16; 17],
    number_link_collection_nodes: u16,
    number_input_button_caps: u16,
    number_input_value_caps: u16,
    number_input_data_indices: u16,
    number_output_button_caps: u16,
    number_output_value_caps: u16,
    number_output_data_indices: u16,
    number_feature_button_caps: u16,
    number_feature_value_caps: u16,
    number_feature_data_indices: u16,
}

#[repr(C)]
struct Overlapped {
    internal: usize,
    internal_high: usize,
    offset: u32,
    offset_high: u32,
    h_event: *mut c_void,
}

struct HidApi {
    get_hid_guid: unsafe extern "system" fn(*mut Guid),
    get_attributes: unsafe extern "system" fn(*mut c_void, *mut HiddAttributes) -> i32,
    get_preparsed_data: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32,
    free_preparsed_data: unsafe extern "system" fn(*mut c_void) -> i32,
    get_caps: unsafe extern "system" fn(*mut c_void, *mut HidpCaps) -> i32,
    flush_queue: unsafe extern "system" fn(*mut c_void) -> i32,
}

unsafe impl Sync for HidApi {}
unsafe impl Send for HidApi {}

static HID_API: OnceLock<Option<HidApi>> = OnceLock::new();

fn hid_api() -> Option<&'static HidApi> {
    HID_API
        .get_or_init(|| unsafe {
            let dll: Vec<u16> = "hid.dll\0".encode_utf16().collect();
            let hmod = LoadLibraryW(dll.as_ptr());
            if hmod.is_null() {
                return None;
            }
            let sym = |name: &[u8]| -> Option<*const c_void> {
                let p = GetProcAddress(hmod, name.as_ptr());
                if p.is_null() { None } else { Some(p) }
            };
            Some(HidApi {
                get_hid_guid: transmute(sym(b"HidD_GetHidGuid\0")?),
                get_attributes: transmute(sym(b"HidD_GetAttributes\0")?),
                get_preparsed_data: transmute(sym(b"HidD_GetPreparsedData\0")?),
                free_preparsed_data: transmute(sym(b"HidD_FreePreparsedData\0")?),
                get_caps: transmute(sym(b"HidP_GetCaps\0")?),
                flush_queue: transmute(sym(b"HidD_FlushQueue\0")?),
            })
        })
        .as_ref()
}

#[link(name = "setupapi")]
extern "system" {
    fn SetupDiGetClassDevsW(
        class_guid: *const Guid,
        enumerator: *const u16,
        hwnd_parent: *mut c_void,
        flags: u32,
    ) -> *mut c_void;
    fn SetupDiEnumDeviceInterfaces(
        device_info_set: *mut c_void,
        device_info_data: *mut c_void,
        interface_class_guid: *const Guid,
        member_index: u32,
        device_interface_data: *mut SpDeviceInterfaceData,
    ) -> i32;
    fn SetupDiGetDeviceInterfaceDetailW(
        device_info_set: *mut c_void,
        device_interface_data: *mut SpDeviceInterfaceData,
        device_interface_detail_data: *mut c_void,
        device_interface_detail_data_size: u32,
        required_size: *mut u32,
        device_info_data: *mut c_void,
    ) -> i32;
    fn SetupDiDestroyDeviceInfoList(device_info_set: *mut c_void) -> i32;
}

#[link(name = "kernel32")]
extern "system" {
    fn LoadLibraryW(lp_lib_file_name: *const u16) -> *mut c_void;
    fn GetProcAddress(h_module: *mut c_void, lp_proc_name: *const u8) -> *const c_void;
    fn CreateFileW(
        file_name: *const u16,
        desired_access: u32,
        share_mode: u32,
        security_attributes: *mut c_void,
        creation_disposition: u32,
        flags_and_attributes: u32,
        template_file: *mut c_void,
    ) -> *mut c_void;
    fn CloseHandle(h_object: *mut c_void) -> i32;
    fn WriteFile(
        h_file: *mut c_void,
        buffer: *const u8,
        number_of_bytes_to_write: u32,
        number_of_bytes_written: *mut u32,
        overlapped: *mut Overlapped,
    ) -> i32;
    fn ReadFile(
        h_file: *mut c_void,
        buffer: *mut u8,
        number_of_bytes_to_read: u32,
        number_of_bytes_read: *mut u32,
        overlapped: *mut Overlapped,
    ) -> i32;
    fn CreateEventW(
        security_attributes: *mut c_void,
        manual_reset: i32,
        initial_state: i32,
        name: *const u16,
    ) -> *mut c_void;
    fn ResetEvent(h_event: *mut c_void) -> i32;
    fn WaitForSingleObject(h_handle: *mut c_void, dw_milliseconds: u32) -> u32;
    fn GetOverlappedResult(
        h_file: *mut c_void,
        overlapped: *mut Overlapped,
        number_of_bytes_transferred: *mut u32,
        b_wait: i32,
    ) -> i32;
    fn CancelIoEx(h_file: *mut c_void, overlapped: *mut Overlapped) -> i32;
}

pub fn find_w100_path() -> Option<Vec<u16>> {
    let api = hid_api()?;
    unsafe {
        let mut guid: Guid = zeroed();
        (api.get_hid_guid)(&mut guid);

        let hdev = SetupDiGetClassDevsW(
            &guid,
            null(),
            null_mut(),
            DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
        );
        if hdev == INVALID_HANDLE_VALUE || hdev.is_null() {
            return None;
        }

        let mut found: Option<Vec<u16>> = None;
        let mut idx: u32 = 0;

        loop {
            let mut did: SpDeviceInterfaceData = zeroed();
            did.cb_size = size_of::<SpDeviceInterfaceData>() as u32;
            if SetupDiEnumDeviceInterfaces(hdev, null_mut(), &guid, idx, &mut did) == 0 {
                break;
            }
            idx += 1;

            let mut req_size: u32 = 0;
            SetupDiGetDeviceInterfaceDetailW(hdev, &mut did, null_mut(), 0, &mut req_size, null_mut());
            if req_size < 8 {
                continue;
            }

            let mut buf = vec![0u8; req_size as usize];
            let cb_size: u32 = if size_of::<usize>() == 8 { 8 } else { 6 };
            buf[0..4].copy_from_slice(&cb_size.to_ne_bytes());

            if SetupDiGetDeviceInterfaceDetailW(
                hdev,
                &mut did,
                buf.as_mut_ptr() as *mut c_void,
                req_size,
                null_mut(),
                null_mut(),
            ) == 0
            {
                continue;
            }

            let path_bytes = &buf[4..];
            let mut path_u16: Vec<u16> = path_bytes
                .chunks_exact(2)
                .map(|c| u16::from_ne_bytes([c[0], c[1]]))
                .take_while(|&w| w != 0)
                .collect();
            path_u16.push(0);

            let path_str = String::from_utf16_lossy(&path_u16[..path_u16.len() - 1]).to_ascii_lowercase();
            if !path_str.contains("vid_2e3c") {
                continue;
            }

            let h = CreateFileW(
                path_u16.as_ptr(),
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                null_mut(),
                OPEN_EXISTING,
                0,
                null_mut(),
            );
            if h == INVALID_HANDLE_VALUE || h.is_null() {
                continue;
            }

            let mut attrs: HiddAttributes = zeroed();
            attrs.size = size_of::<HiddAttributes>() as u32;
            let got_attrs = (api.get_attributes)(h, &mut attrs) != 0;

            let mut matched = false;
            if got_attrs && attrs.vendor_id == W100_VID && attrs.product_id == W100_PID {
                let mut pp: *mut c_void = null_mut();
                if (api.get_preparsed_data)(h, &mut pp) != 0 && !pp.is_null() {
                    let mut caps: HidpCaps = zeroed();
                    if (api.get_caps)(pp, &mut caps) >= 0
                        && caps.usage_page == W100_USAGE_PAGE
                        && caps.usage == W100_USAGE
                        && caps.output_report_byte_length >= 64
                    {
                        matched = true;
                    }
                    (api.free_preparsed_data)(pp);
                }
            }
            CloseHandle(h);

            if matched {
                found = Some(path_u16);
                break;
            }
        }

        SetupDiDestroyDeviceInfoList(hdev);
        found
    }
}

/// Tek bir USB HID oturumu (RAII ile otomatik kapanir)
struct HidSession {
    h: *mut c_void,
    ev_r: *mut c_void,
    ev_w: *mut c_void,
    api: &'static HidApi,
}

impl HidSession {
    fn open() -> Result<Self, String> {
        let api = hid_api().ok_or_else(|| "hid.dll yüklenemedi".to_string())?;
        let path = find_w100_path().ok_or_else(|| "Wraith W100 bağlı değil".to_string())?;
        unsafe {
            let h = CreateFileW(
                path.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                null_mut(),
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED,
                null_mut(),
            );
            if h == INVALID_HANDLE_VALUE || h.is_null() {
                return Err("HID kanalı açılamadı".to_string());
            }
            let ev_r = CreateEventW(null_mut(), 1, 0, null());
            let ev_w = CreateEventW(null_mut(), 1, 0, null());
            if ev_r.is_null() || ev_w.is_null() {
                if !ev_r.is_null() { CloseHandle(ev_r); }
                if !ev_w.is_null() { CloseHandle(ev_w); }
                CloseHandle(h);
                return Err("Event oluşturulamadı".to_string());
            }
            (api.flush_queue)(h);
            Ok(Self { h, ev_r, ev_w, api })
        }
    }

    fn write_pkt(&self, pkt: &[u8; 64]) -> Result<(), String> {
        unsafe {
            ResetEvent(self.ev_w);
            let mut ov: Overlapped = zeroed();
            ov.h_event = self.ev_w;
            let mut written: u32 = 0;
            let ok = WriteFile(self.h, pkt.as_ptr(), 64, &mut written, &mut ov);
            if ok != 0 {
                return Ok(());
            }
            if WaitForSingleObject(self.ev_w, 1000) == WAIT_OBJECT_0 {
                if GetOverlappedResult(self.h, &mut ov, &mut written, 1) != 0 && written == 64 {
                    return Ok(());
                }
            } else {
                CancelIoEx(self.h, &mut ov);
                let _ = GetOverlappedResult(self.h, &mut ov, &mut written, 1);
            }
            Err("HID yazma başarısız".to_string())
        }
    }

    /// Paket gonderip, matcher kosulunu saglayan cevabi bekler (eski kuyruk paketlerini atlar).
    fn send_and_expect<F>(&self, pkt: &[u8; 64], timeout_ms: u32, max_reads: usize, matcher: F) -> Result<[u8; 64], String>
    where
        F: Fn(&[u8; 64]) -> bool,
    {
        unsafe {
            (self.api.flush_queue)(self.h);
            let mut rbuf = [0u8; 64];
            let mut rcnt: u32 = 0;
            let mut ov_r: Overlapped = zeroed();
            ov_r.h_event = self.ev_r;
            ResetEvent(self.ev_r);
            let _ = ReadFile(self.h, rbuf.as_mut_ptr(), 64, &mut rcnt, &mut ov_r);

            if let Err(e) = self.write_pkt(pkt) {
                CancelIoEx(self.h, &mut ov_r);
                let _ = GetOverlappedResult(self.h, &mut ov_r, &mut rcnt, 1);
                return Err(e);
            }

            for _ in 0..max_reads {
                if WaitForSingleObject(self.ev_r, timeout_ms) == WAIT_OBJECT_0 {
                    if GetOverlappedResult(self.h, &mut ov_r, &mut rcnt, 1) != 0 && rcnt >= 64 {
                        if matcher(&rbuf) {
                            return Ok(rbuf);
                        }
                    }
                    ResetEvent(self.ev_r);
                    ov_r = zeroed();
                    ov_r.h_event = self.ev_r;
                    let _ = ReadFile(self.h, rbuf.as_mut_ptr(), 64, &mut rcnt, &mut ov_r);
                } else {
                    CancelIoEx(self.h, &mut ov_r);
                    let _ = GetOverlappedResult(self.h, &mut ov_r, &mut rcnt, 1);
                    break;
                }
            }
            Err("Klavyeden beklenen yanıt gelmedi".to_string())
        }
    }

    fn send_and_collect<F>(
        &self,
        pkt: &[u8; 64],
        expected_count: usize,
        timeout_ms: u32,
        matcher: F,
    ) -> Result<Vec<[u8; 64]>, String>
    where
        F: Fn(&[u8; 64]) -> bool,
    {
        unsafe {
            (self.api.flush_queue)(self.h);
            let mut rbuf = [0u8; 64];
            let mut rcnt: u32 = 0;
            let mut ov_r: Overlapped = zeroed();
            ov_r.h_event = self.ev_r;
            ResetEvent(self.ev_r);
            let _ = ReadFile(self.h, rbuf.as_mut_ptr(), 64, &mut rcnt, &mut ov_r);

            if let Err(e) = self.write_pkt(pkt) {
                CancelIoEx(self.h, &mut ov_r);
                let _ = GetOverlappedResult(self.h, &mut ov_r, &mut rcnt, 1);
                return Err(e);
            }

            let mut out = Vec::with_capacity(expected_count);
            for _ in 0..(expected_count + 6) {
                if WaitForSingleObject(self.ev_r, timeout_ms) == WAIT_OBJECT_0 {
                    if GetOverlappedResult(self.h, &mut ov_r, &mut rcnt, 1) != 0 && rcnt >= 64 {
                        if matcher(&rbuf) {
                            out.push(rbuf);
                            if out.len() >= expected_count {
                                return Ok(out);
                            }
                        }
                    }
                    ResetEvent(self.ev_r);
                    ov_r = zeroed();
                    ov_r.h_event = self.ev_r;
                    let _ = ReadFile(self.h, rbuf.as_mut_ptr(), 64, &mut rcnt, &mut ov_r);
                } else {
                    CancelIoEx(self.h, &mut ov_r);
                    let _ = GetOverlappedResult(self.h, &mut ov_r, &mut rcnt, 1);
                    break;
                }
            }
            Ok(out)
        }
    }

    fn read_once(&self, timeout_ms: u32) -> Option<[u8; 64]> {
        unsafe {
            let mut rbuf = [0u8; 64];
            let mut rcnt: u32 = 0;
            let mut ov_r: Overlapped = zeroed();
            ov_r.h_event = self.ev_r;
            ResetEvent(self.ev_r);
            let _ = ReadFile(self.h, rbuf.as_mut_ptr(), 64, &mut rcnt, &mut ov_r);
            if WaitForSingleObject(self.ev_r, timeout_ms) == WAIT_OBJECT_0 {
                if GetOverlappedResult(self.h, &mut ov_r, &mut rcnt, 1) != 0 && rcnt >= 64 {
                    return Some(rbuf);
                }
            } else {
                CancelIoEx(self.h, &mut ov_r);
                let _ = GetOverlappedResult(self.h, &mut ov_r, &mut rcnt, 1);
            }
            None
        }
    }

    // --- Dahili protokol metodlari ---

    fn get_profile_inner(&self) -> Result<u8, String> {
        let mut pkt = [0u8; 64];
        pkt[0] = 0x01;
        pkt[1] = 0x21;
        pkt[6] = 0x11;
        let r = self.send_and_expect(&pkt, 400, 6, |b| b[0] == 0x01 && b[1] == 0x21 && b[6] == 0x11)?;
        let p = r[7];
        if (1..=4).contains(&p) { Ok(p) } else { Err("Geçersiz profil yanıtı".into()) }
    }

    fn set_profile_inner(&self, profile: u8) -> Result<(), String> {
        if !(1..=4).contains(&profile) {
            return Err("Profil 1-4 arası olmalı".into());
        }
        let mut pkt = [0u8; 64];
        pkt[0] = 0x01;
        pkt[1] = 0x21;
        pkt[6] = 0x12;
        pkt[7] = profile;
        let _ = self.send_and_expect(&pkt, 400, 4, |b| b[0] == 0x01 && b[1] == 0x21 && b[6] == 0x12 && b[7] == profile);
        Ok(())
    }

    fn read_poll_rate_inner(&self) -> Result<u8, String> {
        let mut pkt = [0u8; 64];
        pkt[0] = 0x01;
        pkt[1] = 0x21;
        pkt[5] = 0x01;
        pkt[6] = 0x09;
        let r = self.send_and_expect(&pkt, 400, 6, |b| b[0] == 0x01 && b[1] == 0x21 && b[6] == 0x09)?;
        Ok(r[7])
    }

    fn set_poll_rate_inner(&self, rate: u8) -> Result<(), String> {
        if !matches!(rate, 1 | 2 | 4 | 8) {
            return Err("Polling rate 1, 2, 4 veya 8 (KHz) olmalı".into());
        }
        let mut pkt = [0u8; 64];
        pkt[0] = 0x01;
        pkt[1] = 0x21;
        pkt[6] = 0x09;
        pkt[7] = 0x01;
        pkt[8] = rate;
        self.write_pkt(&pkt)
    }

    fn read_max_travel_inner(&self) -> Result<u16, String> {
        let mut pkt = [0u8; 64];
        pkt[0] = 0x01;
        pkt[1] = 0x21;
        pkt[5] = 0x18;
        pkt[6] = 0x04;
        let r = self.send_and_expect(&pkt, 400, 6, |b| b[0] == 0x01 && b[1] == 0x21 && b[6] == 0x04)?;
        let max_t = u16::from_le_bytes([r[7], r[8]]);
        Ok(if max_t >= 100 && max_t <= 450 { max_t } else { 340 })
    }

    fn read_all_triggers_inner(&self) -> Result<Vec<KeyTrigger>, String> {
        let mut out = Vec::with_capacity(W100_KEYS.len());
        for k in W100_KEYS {
            let row = k.index / 22;
            let col = k.index % 22;
            let mut pkt = [0u8; 64];
            pkt[0] = 0x01;
            pkt[1] = 0x21;
            pkt[5] = 0x18;
            pkt[6] = 0x05;
            pkt[7] = row;
            pkt[8] = col;
            if let Ok(r) = self.send_and_expect(&pkt, 200, 5, |b| b[0] == 0x01 && b[1] == 0x21 && b[6] == 0x05) {
                // JS'de r_js = r[1..64]:
                // mode = r_js[6] = r[7]
                // travel = (r_js[11]<<8)|r_js[7] = (r[12]<<8)|r[8]
                // interval1 (press) = (r_js[13]<<8)|r_js[9] = (r[14]<<8)|r[10]
                // interval2 (release) = (r_js[14]<<8)|r_js[10] = (r[15]<<8)|r[11]
                let mode = r[7];
                let travel = ((r[12] as u16) << 8) | (r[8] as u16);
                let press = ((r[14] as u16) << 8) | (r[10] as u16);
                let release = ((r[15] as u16) << 8) | (r[11] as u16);
                out.push(KeyTrigger {
                    index: k.index,
                    mode,
                    travel,
                    press,
                    release,
                });
            } else {
                out.push(KeyTrigger {
                    index: k.index,
                    mode: 0,
                    travel: 150,
                    press: 20,
                    release: 20,
                });
            }
        }
        Ok(out)
    }

    fn set_triggers_inner(&self, indices: &[u8], mode: u8, travel: u16, press: u16, release: u16) -> Result<(), String> {
        if indices.is_empty() {
            return Err("En az bir tuş seçilmeli".into());
        }
        // JS setAnyTriggerValue:
        // sub[0] = mode (0x00, 0x0C, 0x0D)
        // her tus icin: row = idx / 22, col = idx % 22, sub[col + 1] |= 1 << row
        // sub[23..=30]: travel_lo, travel_lo, press_lo, release_lo, travel_hi, travel_hi, press_hi, release_hi
        // u8[0]=0x21, u8[4]=0x18, u8[5..36]=sub  -> pkt[1]=0x21, pkt[5]=0x18, pkt[6..37]=sub
        let mut sub = [0u8; 31];
        sub[0] = mode;
        for &idx in indices {
            let row = idx / 22;
            let col = (idx % 22) as usize;
            if row < 8 && col < 22 {
                sub[col + 1] |= 1u8 << row;
            }
        }
        sub[23] = (travel & 0xFF) as u8;
        sub[24] = (travel & 0xFF) as u8;
        sub[25] = (press & 0xFF) as u8;
        sub[26] = (release & 0xFF) as u8;
        sub[27] = ((travel >> 8) & 0xFF) as u8;
        sub[28] = ((travel >> 8) & 0xFF) as u8;
        sub[29] = ((press >> 8) & 0xFF) as u8;
        sub[30] = ((release >> 8) & 0xFF) as u8;

        let mut pkt = [0u8; 64];
        pkt[0] = 0x01;
        pkt[1] = 0x21;
        pkt[5] = 0x18;
        pkt[6..37].copy_from_slice(&sub);
        self.write_pkt(&pkt)
    }

    fn reset_triggers_inner(&self) -> Result<(), String> {
        let mut pkt = [0u8; 64];
        pkt[0] = 0x01;
        pkt[1] = 0x21;
        pkt[5] = 0x18;
        pkt[6] = 0x06;
        self.write_pkt(&pkt)
    }

    fn read_dead_band_inner(&self) -> Result<(Vec<u8>, Vec<u8>), String> {
        let mut pkt = [0u8; 64];
        pkt[0] = 0x01;
        pkt[1] = 0x26;
        pkt[2] = 0x00;
        let pkts = self.send_and_collect(&pkt, 5, 300, |b| b[0] == 0x01 && b[1] == 0x26)?;
        let mut raw = [0u8; 264];
        for p in pkts {
            let chunk = p[4] as usize; // pkt[4] = u8[3]
            let len = (p[5] as usize).min(58); // pkt[5] = u8[4]
            let off = chunk * 58;
            if off < 264 {
                let copy_len = len.min(264 - off);
                raw[off..off + copy_len].copy_from_slice(&p[6..6 + copy_len]);
            }
        }
        let mut top = vec![0u8; 132];
        let mut bot = vec![0u8; 132];
        for i in 0..132 {
            top[i] = raw[i * 2];
            bot[i] = raw[i * 2 + 1];
        }
        Ok((top, bot))
    }

    fn set_dead_band_inner(&self, top: &[u8], bot: &[u8]) -> Result<(), String> {
        let mut raw = [0u8; 264];
        for i in 0..132 {
            raw[i * 2] = *top.get(i).unwrap_or(&0);
            raw[i * 2 + 1] = *bot.get(i).unwrap_or(&0);
        }
        let chunk_size = 58usize;
        let total_chunks = (264 + chunk_size - 1) / chunk_size; // 5
        for c in 0..total_chunks {
            let off = c * chunk_size;
            let len = (264 - off).min(chunk_size);
            let mut pkt = [0u8; 64];
            pkt[0] = 0x01;
            pkt[1] = 0x26;
            pkt[2] = 0x01;
            pkt[3] = ((c >> 8) & 0xFF) as u8;
            pkt[4] = (c & 0xFF) as u8;
            pkt[5] = len as u8;
            pkt[6..6 + len].copy_from_slice(&raw[off..off + len]);
            self.write_pkt(&pkt)?;
            std::thread::sleep(Duration::from_millis(8));
        }
        Ok(())
    }

    fn set_calibration_inner(&self, start: bool) -> Result<(), String> {
        let mut pkt = [0u8; 64];
        pkt[0] = 0x01;
        pkt[1] = 0x21;
        pkt[5] = 0x18;
        pkt[6] = 0x08;
        pkt[7] = if start { 0x01 } else { 0x00 };
        self.write_pkt(&pkt)
    }

    fn read_light_inner(&self) -> Result<LightState, String> {
        let mut pkt = [0u8; 64];
        pkt[0] = 0x01;
        pkt[1] = 0x07;
        pkt[2] = 0x01;
        let r = self.send_and_expect(&pkt, 400, 6, |b| b[0] == 0x01 && b[1] == 0x07)?;
        // r_js = r[1..64], payload = r_js[5..] = r[6..]
        Ok(LightState {
            mode: r[6],
            brightness: r[7].min(4),
            speed: r[8].min(4),
            fg_r: r[9],
            fg_g: r[10],
            fg_b: r[11],
            bg_r: r[12],
            bg_g: r[13],
            bg_b: r[14],
            direction: if r[15] > 5 { 0 } else { r[15] },
            full_color: r[16],
            power: r[17],
        })
    }

    fn set_light_inner(&self, st: &LightState) -> Result<(), String> {
        let mut pkt = [0u8; 64];
        pkt[0] = 0x01;
        pkt[1] = 0x07;
        pkt[5] = 0x0E;
        pkt[6] = st.mode;
        pkt[7] = st.brightness.min(4);
        pkt[8] = st.speed.min(4);
        pkt[9] = st.fg_r;
        pkt[10] = st.fg_g;
        pkt[11] = st.fg_b;
        pkt[12] = st.bg_r;
        pkt[13] = st.bg_g;
        pkt[14] = st.bg_b;
        pkt[15] = st.direction;
        pkt[16] = st.full_color;
        pkt[17] = st.power;
        self.write_pkt(&pkt)
    }

    /// 132 slot * 3 bayt (396 bayt) tus bazli ozel RGB haritasini okur (slot 0 veya 1).
    fn read_custom_light_inner(&self, slot: u8) -> Result<Vec<[u8; 3]>, String> {
        let s_flag = if slot == 0 { 0x80 } else { 0x81 };
        let mut pkt = [0u8; 64];
        pkt[0] = 0x01;
        pkt[1] = 0x09;
        pkt[2] = s_flag;
        let pkts = self.send_and_collect(&pkt, 8, 250, |b| b[0] == 0x01 && b[1] == 0x09 && b[2] == s_flag)?;
        let mut raw = [0u8; 396];
        for p in pkts {
            let chunk = p[4] as usize;
            let len = (p[5] as usize).min(54);
            let off = chunk * 54;
            if off < 396 {
                let copy_len = len.min(396 - off);
                raw[off..off + copy_len].copy_from_slice(&p[6..6 + copy_len]);
            }
        }
        let mut colors = vec![[0u8; 3]; 132];
        for i in 0..132 {
            colors[i] = [raw[i * 3], raw[i * 3 + 1], raw[i * 3 + 2]];
        }
        Ok(colors)
    }

    /// 132 slot * 3 bayt (396 bayt) tus bazli ozel RGB haritasini klavyeye yazar (slot 0 veya 1).
    fn set_custom_light_inner(&self, slot: u8, colors: &[[u8; 3]]) -> Result<(), String> {
        let mut raw = [0u8; 396];
        for i in 0..132 {
            if let Some(c) = colors.get(i) {
                raw[i * 3] = c[0];
                raw[i * 3 + 1] = c[1];
                raw[i * 3 + 2] = c[2];
            }
        }
        let slot_b = if slot == 0 { 0x00 } else { 0x01 };
        let chunk_size = 54usize; // 0x36
        let total_chunks = (396 + chunk_size - 1) / chunk_size; // 8
        for c in 0..total_chunks {
            let off = c * chunk_size;
            let len = (396 - off).min(chunk_size);
            let mut pkt = [0u8; 64];
            pkt[0] = 0x01;
            pkt[1] = 0x09;
            pkt[2] = slot_b;
            pkt[3] = ((c >> 8) & 0xFF) as u8;
            pkt[4] = (c & 0xFF) as u8;
            pkt[5] = len as u8;
            pkt[6..6 + len].copy_from_slice(&raw[off..off + len]);
            self.write_pkt(&pkt)?;
            std::thread::sleep(Duration::from_millis(6));
        }
        Ok(())
    }

    fn read_socd_inner(&self) -> Result<SocdState, String> {
        let mut pkt_p = [0u8; 64];
        pkt_p[0] = 0x01;
        pkt_p[1] = 0x24;
        pkt_p[2] = 0x02;
        let power = self
            .send_and_expect(&pkt_p, 350, 6, |b| b[0] == 0x01 && b[1] == 0x24 && b[2] == 0x02)
            .map(|r| r[6] != 0)
            .unwrap_or(false);

        let mut pkt_d = [0u8; 64];
        pkt_d[0] = 0x01;
        pkt_d[1] = 0x24;
        pkt_d[2] = 0x01;
        let pkts = self.send_and_collect(&pkt_d, 2, 250, |b| b[0] == 0x01 && b[1] == 0x24 && b[2] == 0x01)?;
        let mut pairs = Vec::new();
        for p in pkts {
            for slot in 0..10 {
                let off = 6 + slot * 4;
                let state_b = p[off];
                let en = state_b != 0;
                let model = p[off + 1];
                let k1 = p[off + 2];
                let k2 = p[off + 3];
                if state_b == 0x07 && model == 0xFF && k1 == 0xFF && k2 == 0xFF {
                    continue;
                }
                if en && k1 != 0 && k2 != 0 {
                    pairs.push(SocdPair {
                        enabled: en,
                        model: model.min(3),
                        key1_hid: k1,
                        key2_hid: k2,
                    });
                }
            }
        }
        Ok(SocdState { power, pairs })
    }

    fn set_socd_power_inner(&self, enabled: bool) -> Result<(), String> {
        let mut pkt = [0u8; 64];
        pkt[0] = 0x01;
        pkt[1] = 0x24;
        pkt[2] = 0x03;
        pkt[5] = 0x01;
        pkt[6] = if enabled { 0x01 } else { 0x00 };
        self.write_pkt(&pkt)
    }

    fn set_socd_pairs_inner(&self, pairs: &[SocdPair]) -> Result<(), String> {
        for chunk in 0..2usize {
            let mut pkt = [0u8; 64];
            pkt[0] = 0x01;
            pkt[1] = 0x24;
            pkt[2] = 0x00;
            pkt[3] = 0x00;
            pkt[4] = chunk as u8;
            pkt[5] = 0x28; // 40 bayt = 10 cift * 4 bayt
            for slot in 0..10usize {
                let idx = chunk * 10 + slot;
                if let Some(pair) = pairs.get(idx) {
                    let off = 6 + slot * 4;
                    pkt[off] = if pair.enabled { 0x01 } else { 0x00 };
                    pkt[off + 1] = pair.model.min(3);
                    pkt[off + 2] = pair.key1_hid;
                    pkt[off + 3] = pair.key2_hid;
                }
            }
            self.write_pkt(&pkt)?;
            std::thread::sleep(Duration::from_millis(8));
        }
        Ok(())
    }

    fn open_trigger_test_inner(&self) -> Result<(), String> {
        let mut mask = [0u8; 22];
        for k in W100_KEYS {
            let row = k.index / 22;
            let col = (k.index % 22) as usize;
            if row < 8 && col < 22 {
                mask[col] |= 1u8 << row;
            }
        }
        let mut pkt = [0u8; 64];
        pkt[0] = 0x01;
        pkt[1] = 0x21;
        pkt[5] = 0x18;
        pkt[6] = 0x02;
        pkt[7..29].copy_from_slice(&mask);
        self.write_pkt(&pkt)
    }

    fn close_trigger_test_inner(&self) -> Result<(), String> {
        let mut pkt = [0u8; 64];
        pkt[0] = 0x01;
        pkt[1] = 0x21;
        pkt[5] = 0x18;
        pkt[6] = 0x03;
        self.write_pkt(&pkt)
    }

    /// 0x17 Light Sync (canli RAM RGB akisi) moduna girer/cikar.
    fn set_music_rhythm_inner(&self, enable: bool) -> Result<(), String> {
        let mut pkt = [0u8; 64];
        pkt[0] = 0x01;
        pkt[1] = 0x17;
        pkt[5] = 0x02;
        if enable {
            pkt[6] = 0x01;
            pkt[7] = 0x01;
        } else {
            pkt[6] = 0x00;
            pkt[7] = 0x00;
        }
        self.write_pkt(&pkt)
    }

    /// 0x0F ile 132 tusluk (396 bayt) RGB karesini dogrudan klavyenin RAM'ine yazar (flash asindirmaz).
    fn send_live_rgb_inner(&self, colors: &[[u8; 3]; 132]) -> Result<(), String> {
        let mut raw = [0u8; 396];
        for i in 0..132 {
            raw[i * 3] = colors[i][0];
            raw[i * 3 + 1] = colors[i][1];
            raw[i * 3 + 2] = colors[i][2];
        }
        // 8 paket: ilk 7 paket 54 bayt (18 tus), son paket 18 bayt (6 tus)
        for page in 0..8usize {
            let off = page * 54;
            let len = (396 - off).min(54);
            let mut pkt = [0u8; 64];
            pkt[0] = 0x01;
            pkt[1] = 0x0F;
            pkt[2] = 0x00; // ana tuslar
            pkt[3] = 0x00;
            pkt[4] = page as u8;
            pkt[5] = len as u8;
            pkt[6..6 + len].copy_from_slice(&raw[off..off + len]);
            self.write_pkt(&pkt)?;
        }
        Ok(())
    }
}

unsafe impl Send for HidSession {}

impl Drop for HidSession {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.ev_r);
            CloseHandle(self.ev_w);
            CloseHandle(self.h);
        }
    }
}

// === Disariya acik guvenli (kilitli) API ===

pub fn enter_live_rgb() -> Result<(), String> {
    stop_travel_test();
    let _g = hid_lock().lock().unwrap();
    let s = HidSession::open()?;
    s.set_music_rhythm_inner(true)?;
    if let Ok(mut ls) = live_session().lock() {
        *ls = Some(s);
    }
    Ok(())
}

/// Canli RGB karesini gonderir. Baska bir HID komutu (profil degisimi vb.) kilidi tutuyorsa
/// bloklamak yerine bu kareyi atlayip Ok(false) doner.
pub fn send_live_rgb_frame(colors: &[[u8; 3]; 132]) -> Result<bool, String> {
    if TRAVEL_RUNNING.load(Ordering::SeqCst) {
        return Ok(false);
    }
    let Ok(_g) = hid_lock().try_lock() else {
        return Ok(false);
    };
    let mut ls = live_session().lock().unwrap();
    if ls.is_none() {
        let s = HidSession::open()?;
        s.set_music_rhythm_inner(true)?;
        *ls = Some(s);
    }
    if let Some(ref s) = *ls {
        if let Err(e) = s.send_live_rgb_inner(colors) {
            *ls = None;
            return Err(e);
        }
    }
    Ok(true)
}

/// Canli RGB akisindan cikar ve klavyeyi kendi kayitli isik moduna dondurur.
pub fn exit_live_rgb() {
    let _g = hid_lock().lock().unwrap();
    let mut ls = live_session().lock().unwrap();
    if let Some(ref s) = *ls {
        let _ = s.set_music_rhythm_inner(false);
    } else if let Ok(s) = HidSession::open() {
        let _ = s.set_music_rhythm_inner(false);
    }
    *ls = None;
}

pub fn get_profile() -> Result<u8, String> {
    if TRAVEL_RUNNING.load(Ordering::SeqCst) {
        return Err("Travel Test açıkken profil okunamadı".into());
    }
    let _g = hid_lock().lock().unwrap();
    release_live_session_unlocked();
    HidSession::open()?.get_profile_inner()
}

pub fn set_profile(profile: u8) -> Result<(), String> {
    stop_travel_test();
    let _g = hid_lock().lock().unwrap();
    release_live_session_unlocked();
    HidSession::open()?.set_profile_inner(profile)
}

pub fn set_poll_rate(rate: u8) -> Result<(), String> {
    stop_travel_test();
    let _g = hid_lock().lock().unwrap();
    release_live_session_unlocked();
    HidSession::open()?.set_poll_rate_inner(rate)
}

pub fn set_triggers(indices: &[u8], mode: u8, travel: u16, press: u16, release: u16) -> Result<(), String> {
    stop_travel_test();
    let _g = hid_lock().lock().unwrap();
    release_live_session_unlocked();
    HidSession::open()?.set_triggers_inner(indices, mode, travel, press, release)
}

pub fn reset_triggers() -> Result<(), String> {
    stop_travel_test();
    let _g = hid_lock().lock().unwrap();
    release_live_session_unlocked();
    HidSession::open()?.reset_triggers_inner()
}

pub fn set_dead_band(top: &[u8], bot: &[u8]) -> Result<(), String> {
    stop_travel_test();
    let _g = hid_lock().lock().unwrap();
    release_live_session_unlocked();
    HidSession::open()?.set_dead_band_inner(top, bot)
}

pub fn set_calibration(start: bool) -> Result<(), String> {
    stop_travel_test();
    let _g = hid_lock().lock().unwrap();
    release_live_session_unlocked();
    HidSession::open()?.set_calibration_inner(start)
}

pub fn set_light(st: &LightState) -> Result<(), String> {
    stop_travel_test();
    let _g = hid_lock().lock().unwrap();
    release_live_session_unlocked();
    HidSession::open()?.set_light_inner(st)
}

pub fn read_custom_light(slot: u8) -> Result<Vec<[u8; 3]>, String> {
    stop_travel_test();
    let _g = hid_lock().lock().unwrap();
    release_live_session_unlocked();
    HidSession::open()?.read_custom_light_inner(slot)
}

pub fn set_custom_light(slot: u8, colors: &[[u8; 3]], activate_brightness: Option<u8>) -> Result<(), String> {
    stop_travel_test();
    let _g = hid_lock().lock().unwrap();
    release_live_session_unlocked();
    let s = HidSession::open()?;
    s.set_custom_light_inner(slot, colors)?;
    if let Some(br) = activate_brightness {
        // Ozel (mode=10) moda gecirerek boyanan tuslari aninda goster
        let mut cur = s.read_light_inner().unwrap_or_default();
        cur.mode = 10;
        cur.brightness = br.min(4);
        cur.power = 0;
        s.set_light_inner(&cur)?;
    }
    Ok(())
}

/// Aktif profilin RGB isik ayarini (ve mode==10 ise ozel tus boyamasini) hedef profile kopyalar,
/// ardindan tekrar baslangic profiline doner.
pub fn copy_light_to_profile(target_profile: u8) -> Result<u8, String> {
    if !(1..=4).contains(&target_profile) {
        return Err("Geçersiz hedef profil (1-4)".into());
    }
    stop_travel_test();
    let _g = hid_lock().lock().unwrap();
    release_live_session_unlocked();
    let s = HidSession::open()?;
    let orig = s.get_profile_inner().unwrap_or(1);
    if orig == target_profile {
        return Ok(orig);
    }
    let light = s.read_light_inner()?;
    let custom = if light.mode == 10 {
        s.read_custom_light_inner(0).ok()
    } else {
        None
    };

    s.set_profile_inner(target_profile)?;
    std::thread::sleep(Duration::from_millis(260));
    if let Some(ref cols) = custom {
        let _ = s.set_custom_light_inner(0, cols);
        std::thread::sleep(Duration::from_millis(40));
    }
    let write_res = s.set_light_inner(&light);
    std::thread::sleep(Duration::from_millis(80));
    let _ = s.set_profile_inner(orig);
    std::thread::sleep(Duration::from_millis(240));
    write_res?;
    Ok(orig)
}

pub fn set_socd_power(enabled: bool) -> Result<(), String> {
    stop_travel_test();
    let _g = hid_lock().lock().unwrap();
    release_live_session_unlocked();
    HidSession::open()?.set_socd_power_inner(enabled)
}

pub fn set_socd_pairs(pairs: &[SocdPair]) -> Result<(), String> {
    stop_travel_test();
    let _g = hid_lock().lock().unwrap();
    release_live_session_unlocked();
    HidSession::open()?.set_socd_pairs_inner(pairs)
}

/// Tek bir USB oturumunda W100'un tum ayarlarini (~0.3 sn) okur.
pub fn read_full_snapshot() -> Result<DeviceSnapshot, String> {
    stop_travel_test();
    // Travel test thread'inin cikmasini kisa sure bekle
    for _ in 0..20 {
        if !TRAVEL_RUNNING.load(Ordering::SeqCst) {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    let _g = hid_lock().lock().unwrap();
    release_live_session_unlocked();
    let s = HidSession::open()?;
    let profile = s.get_profile_inner().unwrap_or(1);
    let poll_rate = s.read_poll_rate_inner().unwrap_or(8);
    let max_travel = s.read_max_travel_inner().unwrap_or(340);
    let triggers = s.read_all_triggers_inner()?;
    let (deadband_top, deadband_bottom) = s
        .read_dead_band_inner()
        .unwrap_or_else(|_| (vec![0u8; 132], vec![0u8; 132]));
    let light = s.read_light_inner().unwrap_or_default();
    let socd = s.read_socd_inner().unwrap_or(SocdState {
        power: false,
        pairs: Vec::new(),
    });
    Ok(DeviceSnapshot {
        profile,
        poll_rate,
        max_travel,
        triggers,
        deadband_top,
        deadband_bottom,
        light,
        socd,
    })
}

/// Canli Travel Test akisini arka plan thread'inde baslatir (UI 5 sn ping atmazsa otomatik kapanir).
pub fn start_travel_test() -> Result<(), String> {
    let ping = TRAVEL_LAST_PING.get_or_init(|| Mutex::new(Instant::now()));
    *ping.lock().unwrap() = Instant::now();
    let live = Arc::clone(TRAVEL_LIVE.get_or_init(|| Arc::new(Mutex::new(TravelLive::default()))));

    if TRAVEL_RUNNING.load(Ordering::SeqCst) {
        return Ok(());
    }
    TRAVEL_STOP.store(false, Ordering::SeqCst);
    TRAVEL_RUNNING.store(true, Ordering::SeqCst);

    std::thread::spawn(move || {
        let _g = hid_lock().lock().unwrap();
        release_live_session_unlocked();
        if let Ok(s) = HidSession::open() {
            if s.open_trigger_test_inner().is_ok() {
                if let Ok(mut l) = live.lock() {
                    l.active = true;
                }
                while !TRAVEL_STOP.load(Ordering::SeqCst) {
                    // 6 saniye boyunca UI sormadiysa otomatik kapat
                    let stale = TRAVEL_LAST_PING
                        .get()
                        .and_then(|m| m.lock().ok().map(|t| t.elapsed() > Duration::from_secs(6)))
                        .unwrap_or(false);
                    if stale {
                        break;
                    }
                    if let Some(b) = s.read_once(80) {
                        // 0x01, 0x21, ..., pkt[6]=0x01 -> row=pkt[7], col=pkt[8], travel=(pkt[10]<<8)|pkt[9]
                        if b[0] == 0x01 && b[1] == 0x21 && b[6] == 0x01 {
                            let row = b[7];
                            let col = b[8];
                            let travel = ((b[10] as u16) << 8) | (b[9] as u16);
                            let idx = row.saturating_mul(22).saturating_add(col);
                            if let Ok(mut l) = live.lock() {
                                l.key_index = idx;
                                l.travel = travel;
                                l.seq = l.seq.wrapping_add(1);
                            }
                        }
                    }
                }
                let _ = s.close_trigger_test_inner();
            }
        }
        if let Ok(mut l) = live.lock() {
            l.active = false;
            l.travel = 0;
        }
        TRAVEL_RUNNING.store(false, Ordering::SeqCst);
    });

    Ok(())
}
