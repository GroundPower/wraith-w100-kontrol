// Wraith W100 Aurora Tarzi Canli Katmanli RGB Motoru (Saf Rust, sifir harici crate)
// - 0x17 (Light Sync) + 0x0F (RAM RGB akisi) ile flash bellegi asindirmadan ~25-35 FPS canli efektler
// - Arka plan katmanlari: WASAPI Ses Ekolayziri, Bass Nabiz, Ekran Ambilight, Kuzey Isiklari (Plazma),
//   Gokkusagi Dalgasi, Matrix Yagmuru, Ates, Nefes, Sabit/Kapali
// - Ust katmanlar (Aurora tarzi): F1-F12 Canli CPU/RAM Bari, Oyun Tuslari Vurgusu (WASD/FPS/MOBA),
//   Ctrl/Alt/Win Kisayol & Caps Lock Gostergesi, Basilan Tus Dalga Efekti (anti-cheat guvenli, hook yok)

use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use crate::hid;
use crate::layout::W100_KEYS;

// === Aurora Ayar Yapisi ===

#[derive(Debug, Clone)]
pub struct AuroraConfig {
    pub enabled: bool,
    pub base_mode: String, // "audio_bars" | "audio_wave" | "ambilight" | "plasma" | "rainbow" | "matrix" | "fire" | "breathing" | "solid" | "off"
    pub fps: u8,           // 15..=40
    pub brightness: u8,    // 10..=100 (%)
    pub speed: u8,         // 10..=200 (%)
    pub color1: [u8; 3],
    pub color2: [u8; 3],
    pub audio_palette: String, // "neon" | "fire" | "matrix" | "rainbow" | "custom"
    pub audio_gain: u16,       // 30..=350 (%)
    pub ambilight_sat: u16,    // 100..=260 (%)
    // Ust katmanlar (overlays)
    pub sys_bar: String,       // "off" | "cpu" | "ram"
    pub gaming_preset: String, // "off" | "wasd" | "fps" | "moba"
    pub gaming_color: [u8; 3],
    pub shortcut_overlay: bool,
    pub caps_color: [u8; 3],
    pub reactive_overlay: bool,
    pub reactive_color: [u8; 3],
}

impl Default for AuroraConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            base_mode: "audio_bars".to_string(),
            fps: 30,
            brightness: 95,
            speed: 100,
            color1: [0, 229, 255],
            color2: [168, 85, 247],
            audio_palette: "neon".to_string(),
            audio_gain: 135,
            ambilight_sat: 165,
            sys_bar: "cpu".to_string(),
            gaming_preset: "wasd".to_string(),
            gaming_color: [255, 255, 255],
            shortcut_overlay: true,
            caps_color: [255, 45, 45],
            reactive_overlay: true,
            reactive_color: [255, 255, 255],
        }
    }
}

#[derive(Debug, Clone)]
pub struct AuroraStatus {
    pub config: AuroraConfig,
    pub running: bool,
    pub frames: [[u8; 3]; 132],
    pub audio_ok: bool,
    pub audio_peak: u8,
    pub cpu_pct: u8,
    pub ram_pct: u8,
    pub actual_fps: u8,
    pub last_err: String,
}

static AURORA_CFG: OnceLock<Mutex<AuroraConfig>> = OnceLock::new();
static AURORA_STATUS: OnceLock<Mutex<AuroraStatus>> = OnceLock::new();
static AURORA_RUNNING: AtomicBool = AtomicBool::new(false);
static AURORA_STOP: AtomicBool = AtomicBool::new(false);

fn cfg_store() -> &'static Mutex<AuroraConfig> {
    AURORA_CFG.get_or_init(|| Mutex::new(AuroraConfig::default()))
}

fn status_store() -> &'static Mutex<AuroraStatus> {
    AURORA_STATUS.get_or_init(|| {
        Mutex::new(AuroraStatus {
            config: AuroraConfig::default(),
            running: false,
            frames: [[0u8; 3]; 132],
            audio_ok: false,
            audio_peak: 0,
            cpu_pct: 0,
            ram_pct: 0,
            actual_fps: 0,
            last_err: String::new(),
        })
    })
}

pub fn is_running() -> bool {
    AURORA_RUNNING.load(Ordering::SeqCst)
}

pub fn get_config() -> AuroraConfig {
    cfg_store().lock().unwrap().clone()
}

pub fn get_status() -> AuroraStatus {
    let mut st = status_store().lock().unwrap().clone();
    st.config = get_config();
    st.running = is_running();
    st
}

pub fn set_config(mut new_cfg: AuroraConfig) -> Result<(), String> {
    new_cfg.fps = new_cfg.fps.clamp(10, 40);
    new_cfg.brightness = new_cfg.brightness.clamp(10, 100);
    new_cfg.speed = new_cfg.speed.clamp(10, 250);
    new_cfg.audio_gain = new_cfg.audio_gain.clamp(25, 350);
    new_cfg.ambilight_sat = new_cfg.ambilight_sat.clamp(100, 260);
    let want_on = new_cfg.enabled;
    {
        let mut g = cfg_store().lock().unwrap();
        *g = new_cfg.clone();
    }
    if let Ok(mut st) = status_store().lock() {
        st.config = new_cfg;
    }
    if want_on {
        start()
    } else {
        stop();
        Ok(())
    }
}

pub fn toggle() -> Result<bool, String> {
    let mut c = get_config();
    c.enabled = !is_running();
    let on = c.enabled;
    set_config(c)?;
    Ok(on)
}

pub fn start() -> Result<(), String> {
    if let Ok(mut g) = cfg_store().lock() {
        g.enabled = true;
    }
    if AURORA_RUNNING.load(Ordering::SeqCst) {
        return Ok(());
    }
    // Ilk giriste klavyeyi 0x17 Light Sync moduna al
    hid::enter_live_rgb()?;
    AURORA_STOP.store(false, Ordering::SeqCst);
    AURORA_RUNNING.store(true, Ordering::SeqCst);
    if let Ok(mut st) = status_store().lock() {
        st.running = true;
        st.last_err.clear();
    }
    thread::spawn(aurora_loop);
    Ok(())
}

pub fn stop() {
    if let Ok(mut g) = cfg_store().lock() {
        g.enabled = false;
    }
    if !AURORA_RUNNING.load(Ordering::SeqCst) {
        return;
    }
    AURORA_STOP.store(true, Ordering::SeqCst);
    for _ in 0..40 {
        if !AURORA_RUNNING.load(Ordering::SeqCst) {
            break;
        }
        thread::sleep(Duration::from_millis(15));
    }
}

// === Win32 FFI (Sistem, Klavye Durumu, GDI Ambilight, WASAPI COM) ===

#[repr(C)]
#[derive(Clone, Copy)]
struct Guid {
    d1: u32,
    d2: u16,
    d3: u16,
    d4: [u8; 8],
}

#[repr(C)]
struct FileTime {
    low: u32,
    high: u32,
}

#[repr(C)]
struct MemoryStatusEx {
    dw_length: u32,
    dw_memory_load: u32,
    ull_total_phys: u64,
    ull_avail_phys: u64,
    ull_total_page_file: u64,
    ull_avail_page_file: u64,
    ull_total_virtual: u64,
    ull_avail_virtual: u64,
    ull_avail_extended_virtual: u64,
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

#[repr(C, packed)]
struct WaveFormatEx {
    w_format_tag: u16,
    n_channels: u16,
    n_samples_per_sec: u32,
    n_avg_bytes_per_sec: u32,
    n_block_align: u16,
    w_bits_per_sample: u16,
    cb_size: u16,
}

#[link(name = "kernel32")]
extern "system" {
    fn GetSystemTimes(idle: *mut FileTime, kernel: *mut FileTime, user: *mut FileTime) -> i32;
    fn GlobalMemoryStatusEx(lp_buffer: *mut MemoryStatusEx) -> i32;
}

#[link(name = "user32")]
extern "system" {
    fn GetAsyncKeyState(v_key: i32) -> i16;
    fn GetKeyState(n_virt_key: i32) -> i16;
    fn GetSystemMetrics(n_index: i32) -> i32;
    fn GetDC(hwnd: *mut c_void) -> *mut c_void;
    fn ReleaseDC(hwnd: *mut c_void, hdc: *mut c_void) -> i32;
}

#[link(name = "gdi32")]
extern "system" {
    fn CreateCompatibleDC(hdc: *mut c_void) -> *mut c_void;
    fn DeleteDC(hdc: *mut c_void) -> i32;
    fn SelectObject(hdc: *mut c_void, h: *mut c_void) -> *mut c_void;
    fn DeleteObject(ho: *mut c_void) -> i32;
    fn CreateDIBSection(
        hdc: *mut c_void,
        pbmi: *const BitmapInfoHeader,
        usage: u32,
        ppv_bits: *mut *mut c_void,
        h_section: *mut c_void,
        offset: u32,
    ) -> *mut c_void;
    fn SetStretchBltMode(hdc: *mut c_void, mode: i32) -> i32;
    fn SetBrushOrgEx(hdc: *mut c_void, x: i32, y: i32, lppt: *mut c_void) -> i32;
    fn StretchBlt(
        hdc_dest: *mut c_void,
        x_dest: i32,
        y_dest: i32,
        w_dest: i32,
        h_dest: i32,
        hdc_src: *mut c_void,
        x_src: i32,
        y_src: i32,
        w_src: i32,
        h_src: i32,
        rop: u32,
    ) -> i32;
}

#[link(name = "ole32")]
extern "system" {
    fn CoInitializeEx(pv_reserved: *mut c_void, dw_coinit: u32) -> i32;
    fn CoUninitialize();
    fn CoCreateInstance(
        rclsid: *const Guid,
        p_unk_outer: *mut c_void,
        dw_cls_context: u32,
        riid: *const Guid,
        ppv: *mut *mut c_void,
    ) -> i32;
    fn CoTaskMemFree(pv: *mut c_void);
}

// === Sistem CPU / RAM Olcer ===

struct SysMetrics {
    prev_idle: u64,
    prev_total: u64,
    cpu_pct: f32,
    ram_pct: f32,
    last_sample: Instant,
}

impl SysMetrics {
    fn new() -> Self {
        let mut s = Self {
            prev_idle: 0,
            prev_total: 0,
            cpu_pct: 0.0,
            ram_pct: 0.0,
            last_sample: Instant::now() - Duration::from_secs(2),
        };
        s.poll();
        s
    }

    fn poll(&mut self) {
        if self.last_sample.elapsed() < Duration::from_millis(450) {
            return;
        }
        self.last_sample = Instant::now();
        unsafe {
            let mut idle: FileTime = zeroed();
            let mut kernel: FileTime = zeroed();
            let mut user: FileTime = zeroed();
            if GetSystemTimes(&mut idle, &mut kernel, &mut user) != 0 {
                let i = ((idle.high as u64) << 32) | (idle.low as u64);
                let k = ((kernel.high as u64) << 32) | (kernel.low as u64);
                let u = ((user.high as u64) << 32) | (user.low as u64);
                let tot = k.saturating_add(u);
                if self.prev_total > 0 && tot > self.prev_total {
                    let dt = (tot - self.prev_total) as f64;
                    let di = i.saturating_sub(self.prev_idle) as f64;
                    let raw = (((dt - di) / dt) * 100.0).clamp(0.0, 100.0) as f32;
                    self.cpu_pct = self.cpu_pct * 0.4 + raw * 0.6;
                }
                self.prev_idle = i;
                self.prev_total = tot;
            }
            let mut mem: MemoryStatusEx = zeroed();
            mem.dw_length = size_of::<MemoryStatusEx>() as u32;
            if GlobalMemoryStatusEx(&mut mem) != 0 {
                self.ram_pct = (mem.dw_memory_load as f32).clamp(0.0, 100.0);
            }
        }
    }
}

// === GDI Ekran Ambilight (22x6 donanim olceklemeli) ===

struct ScreenSampler {
    mem_dc: *mut c_void,
    bmp: *mut c_void,
    old_obj: *mut c_void,
    bits: *mut u8,
    smooth: [[f32; 3]; 132],
}

impl ScreenSampler {
    fn new() -> Option<Self> {
        unsafe {
            let screen_dc = GetDC(null_mut());
            if screen_dc.is_null() {
                return None;
            }
            let mem_dc = CreateCompatibleDC(screen_dc);
            if mem_dc.is_null() {
                ReleaseDC(null_mut(), screen_dc);
                return None;
            }
            let mut bi: BitmapInfoHeader = zeroed();
            bi.bi_size = size_of::<BitmapInfoHeader>() as u32;
            bi.bi_width = 22;
            bi.bi_height = -6; // ustten asagiya
            bi.bi_planes = 1;
            bi.bi_bit_count = 32;
            let mut bits: *mut c_void = null_mut();
            let bmp = CreateDIBSection(mem_dc, &bi, 0, &mut bits, null_mut(), 0);
            ReleaseDC(null_mut(), screen_dc);
            if bmp.is_null() || bits.is_null() {
                DeleteDC(mem_dc);
                return None;
            }
            let old_obj = SelectObject(mem_dc, bmp);
            SetStretchBltMode(mem_dc, 4); // HALFTONE
            SetBrushOrgEx(mem_dc, 0, 0, null_mut());
            Some(Self {
                mem_dc,
                bmp,
                old_obj,
                bits: bits as *mut u8,
                smooth: [[0.0; 3]; 132],
            })
        }
    }

    fn sample(&mut self, sat_boost: f32) -> [[u8; 3]; 132] {
        let mut out = [[0u8; 3]; 132];
        unsafe {
            let sw = GetSystemMetrics(0).max(1);
            let sh = GetSystemMetrics(1).max(1);
            let screen_dc = GetDC(null_mut());
            let mut captured = false;
            if !screen_dc.is_null() {
                captured = StretchBlt(
                    self.mem_dc,
                    0,
                    0,
                    22,
                    6,
                    screen_dc,
                    0,
                    0,
                    sw,
                    sh,
                    0x00CC_0020, // SRCCOPY
                ) != 0;
                ReleaseDC(null_mut(), screen_dc);
            }
            if captured {
                let px = std::slice::from_raw_parts(self.bits, 22 * 6 * 4);
                for i in 0..132 {
                    let b = px[i * 4] as f32;
                    let g = px[i * 4 + 1] as f32;
                    let r = px[i * 4 + 2] as f32;
                    // Doygunluk artir (ekran renkleri LED'de daha canli gorunsun)
                    let avg = (r + g + b) / 3.0;
                    let nr = (avg + (r - avg) * sat_boost).clamp(0.0, 255.0);
                    let ng = (avg + (g - avg) * sat_boost).clamp(0.0, 255.0);
                    let nb = (avg + (b - avg) * sat_boost).clamp(0.0, 255.0);
                    self.smooth[i][0] = self.smooth[i][0] * 0.72 + nr * 0.28;
                    self.smooth[i][1] = self.smooth[i][1] * 0.72 + ng * 0.28;
                    self.smooth[i][2] = self.smooth[i][2] * 0.72 + nb * 0.28;
                }
            }
            for i in 0..132 {
                out[i] = [
                    self.smooth[i][0].round() as u8,
                    self.smooth[i][1].round() as u8,
                    self.smooth[i][2].round() as u8,
                ];
            }
        }
        out
    }
}

impl Drop for ScreenSampler {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.mem_dc, self.old_obj);
            DeleteObject(self.bmp);
            DeleteDC(self.mem_dc);
        }
    }
}

// === WASAPI Loopback Ses Yakalayici (Saf COM, harici crate yok) ===

const CLSID_MMDEVICE_ENUMERATOR: Guid = Guid {
    d1: 0xBCDE_0395,
    d2: 0xE52F,
    d3: 0x467C,
    d4: [0x8E, 0x3D, 0xC4, 0x57, 0x92, 0x91, 0x69, 0x2E],
};
const IID_IMMDEVICE_ENUMERATOR: Guid = Guid {
    d1: 0xA956_64D2,
    d2: 0x9614,
    d3: 0x4F35,
    d4: [0xA7, 0x46, 0xDE, 0x8D, 0xB6, 0x36, 0x17, 0xE6],
};
const IID_IAUDIO_CLIENT: Guid = Guid {
    d1: 0x1CB9_AD4C,
    d2: 0xDBFA,
    d3: 0x4C32,
    d4: [0xB1, 0x78, 0xC2, 0xF5, 0x68, 0xA7, 0x03, 0xB2],
};
const IID_IAUDIO_CAPTURE_CLIENT: Guid = Guid {
    d1: 0xC8AD_BD64,
    d2: 0xE71E,
    d3: 0x48A0,
    d4: [0xA4, 0xDE, 0x18, 0x5C, 0x39, 0x5C, 0xD3, 0x17],
};

unsafe fn com_release(obj: *mut c_void) {
    if obj.is_null() {
        return;
    }
    let vtbl = *(obj as *const *const *const c_void);
    let f: extern "system" fn(*mut c_void) -> u32 = std::mem::transmute(*vtbl.add(2));
    f(obj);
}

struct WasapiLoopback {
    audio_client: *mut c_void,
    capture_client: *mut c_void,
    sample_rate: u32,
    channels: usize,
    is_float: bool,
    bits: u16,
    ring: [f32; 512],
    ring_pos: usize,
    bands: [f32; 22],
    bass: f32,
    peak: f32,
}

impl WasapiLoopback {
    fn open() -> Option<Self> {
        unsafe {
            let mut enumerator: *mut c_void = null_mut();
            let hr = CoCreateInstance(
                &CLSID_MMDEVICE_ENUMERATOR,
                null_mut(),
                23, // CLSCTX_ALL
                &IID_IMMDEVICE_ENUMERATOR,
                &mut enumerator,
            );
            if hr < 0 || enumerator.is_null() {
                return None;
            }

            // IMMDeviceEnumerator::GetDefaultAudioEndpoint (vtbl[4])
            let mut device: *mut c_void = null_mut();
            let vtbl_e = *(enumerator as *const *const *const c_void);
            let get_def: extern "system" fn(*mut c_void, u32, u32, *mut *mut c_void) -> i32 =
                std::mem::transmute(*vtbl_e.add(4));
            let hr = get_def(enumerator, 0 /* eRender */, 0 /* eConsole */, &mut device);
            com_release(enumerator);
            if hr < 0 || device.is_null() {
                return None;
            }

            // IMMDevice::Activate (vtbl[3])
            let mut audio_client: *mut c_void = null_mut();
            let vtbl_d = *(device as *const *const *const c_void);
            let activate: extern "system" fn(
                *mut c_void,
                *const Guid,
                u32,
                *mut c_void,
                *mut *mut c_void,
            ) -> i32 = std::mem::transmute(*vtbl_d.add(3));
            let hr = activate(device, &IID_IAUDIO_CLIENT, 23, null_mut(), &mut audio_client);
            com_release(device);
            if hr < 0 || audio_client.is_null() {
                return None;
            }

            // IAudioClient::GetMixFormat (vtbl[8])
            let mut wfx_ptr: *mut WaveFormatEx = null_mut();
            let vtbl_ac = *(audio_client as *const *const *const c_void);
            let get_mix: extern "system" fn(*mut c_void, *mut *mut WaveFormatEx) -> i32 =
                std::mem::transmute(*vtbl_ac.add(8));
            let hr = get_mix(audio_client, &mut wfx_ptr);
            if hr < 0 || wfx_ptr.is_null() {
                com_release(audio_client);
                return None;
            }

            let wfx = std::ptr::read_unaligned(wfx_ptr);
            let sample_rate = wfx.n_samples_per_sec.max(8000);
            let channels = (wfx.n_channels as usize).max(1);
            let bits = wfx.w_bits_per_sample;
            let is_float = if wfx.w_format_tag == 3 {
                true
            } else if wfx.w_format_tag == 0xFFFE && wfx.cb_size >= 22 {
                // WAVEFORMATEXTENSIBLE: 18 (WAVEFORMATEX) + 2 (wValidBits) + 4 (dwChannelMask) = 24 -> SubFormat.Data1
                let sub_d1 = std::ptr::read_unaligned((wfx_ptr as *const u8).add(24) as *const u32);
                sub_d1 == 3
            } else {
                false
            };

            // IAudioClient::Initialize (vtbl[3]): SHARED(0), LOOPBACK(0x00020000), 100ms
            let init_fn: extern "system" fn(
                *mut c_void,
                u32,
                u32,
                i64,
                i64,
                *const WaveFormatEx,
                *const Guid,
            ) -> i32 = std::mem::transmute(*vtbl_ac.add(3));
            let hr = init_fn(
                audio_client,
                0,
                0x0002_0000, // AUDCLNT_STREAMFLAGS_LOOPBACK
                1_000_000,   // 100 ms (100ns birimi)
                0,
                wfx_ptr,
                null(),
            );
            CoTaskMemFree(wfx_ptr as *mut c_void);
            if hr < 0 {
                com_release(audio_client);
                return None;
            }

            // IAudioClient::GetService (vtbl[14]) -> IAudioCaptureClient
            let mut capture_client: *mut c_void = null_mut();
            let get_svc: extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> i32 =
                std::mem::transmute(*vtbl_ac.add(14));
            let hr = get_svc(audio_client, &IID_IAUDIO_CAPTURE_CLIENT, &mut capture_client);
            if hr < 0 || capture_client.is_null() {
                com_release(audio_client);
                return None;
            }

            // IAudioClient::Start (vtbl[10])
            let start_fn: extern "system" fn(*mut c_void) -> i32 = std::mem::transmute(*vtbl_ac.add(10));
            if start_fn(audio_client) < 0 {
                com_release(capture_client);
                com_release(audio_client);
                return None;
            }

            Some(Self {
                audio_client,
                capture_client,
                sample_rate,
                channels,
                is_float,
                bits,
                ring: [0.0; 512],
                ring_pos: 0,
                bands: [0.0; 22],
                bass: 0.0,
                peak: 0.0,
            })
        }
    }

    /// Bekleyen ses paketlerini okur, 22 bant spektrumunu gunceller.
    /// Cihaz degistiyse Err(()) doner (cagiran yeniden acar).
    fn poll(&mut self, gain: f32) -> Result<(), ()> {
        let mut got_audio = false;
        unsafe {
            let vtbl = *(self.capture_client as *const *const *const c_void);
            let get_next: extern "system" fn(*mut c_void, *mut u32) -> i32 =
                std::mem::transmute(*vtbl.add(5));
            let get_buf: extern "system" fn(
                *mut c_void,
                *mut *mut u8,
                *mut u32,
                *mut u32,
                *mut u64,
                *mut u64,
            ) -> i32 = std::mem::transmute(*vtbl.add(3));
            let rel_buf: extern "system" fn(*mut c_void, u32) -> i32 =
                std::mem::transmute(*vtbl.add(4));

            for _ in 0..16 {
                let mut pkt_frames: u32 = 0;
                let hr = get_next(self.capture_client, &mut pkt_frames);
                if hr < 0 {
                    return Err(());
                }
                if pkt_frames == 0 {
                    break;
                }
                let mut data_ptr: *mut u8 = null_mut();
                let mut num_frames: u32 = 0;
                let mut flags: u32 = 0;
                let mut dev_pos: u64 = 0;
                let mut qpc_pos: u64 = 0;
                let hr = get_buf(
                    self.capture_client,
                    &mut data_ptr,
                    &mut num_frames,
                    &mut flags,
                    &mut dev_pos,
                    &mut qpc_pos,
                );
                if hr < 0 {
                    return Err(());
                }
                let silent = (flags & 0x2) != 0 || data_ptr.is_null();
                if silent {
                    for _ in 0..num_frames {
                        self.ring[self.ring_pos] = 0.0;
                        self.ring_pos = (self.ring_pos + 1) & 511;
                    }
                } else {
                    got_audio = true;
                    let ch = self.channels;
                    if self.is_float && self.bits == 32 {
                        let samples = std::slice::from_raw_parts(
                            data_ptr as *const f32,
                            num_frames as usize * ch,
                        );
                        for f in 0..num_frames as usize {
                            let mut sum = 0.0f32;
                            for c in 0..ch {
                                sum += samples[f * ch + c];
                            }
                            self.ring[self.ring_pos] = sum / ch as f32;
                            self.ring_pos = (self.ring_pos + 1) & 511;
                        }
                    } else if self.bits == 16 {
                        let samples = std::slice::from_raw_parts(
                            data_ptr as *const i16,
                            num_frames as usize * ch,
                        );
                        for f in 0..num_frames as usize {
                            let mut sum = 0.0f32;
                            for c in 0..ch {
                                sum += samples[f * ch + c] as f32 / 32768.0;
                            }
                            self.ring[self.ring_pos] = sum / ch as f32;
                            self.ring_pos = (self.ring_pos + 1) & 511;
                        }
                    }
                }
                let _ = rel_buf(self.capture_client, num_frames);
            }
        }

        if !got_audio {
            // Ses yoksa barlar yumusakca insin
            for b in &mut self.bands {
                *b *= 0.80;
            }
            self.bass *= 0.80;
            self.peak *= 0.80;
            return Ok(());
        }

        // Hann penceresi ile 512 ornek uzerinde 22 logaritmik frekans bandi (Goertzel DFT)
        let mut win = [0.0f32; 512];
        let mut rms = 0.0f32;
        for i in 0..512 {
            let s = self.ring[(self.ring_pos + i) & 511];
            rms += s * s;
            let w = 0.5 * (1.0 - (2.0 * std::f32::consts::PI * i as f32 / 511.0).cos());
            win[i] = s * w;
        }
        rms = (rms / 512.0).sqrt();
        self.peak = self.peak * 0.65 + (rms * gain * 3.8).clamp(0.0, 1.0) * 0.35;

        let sr = self.sample_rate as f32;
        let f_min = 48.0f32;
        let f_max = 9500.0f32;
        for b in 0..22 {
            let ratio = b as f32 / 21.0;
            let freq = f_min * (f_max / f_min).powf(ratio);
            let omega = 2.0 * std::f32::consts::PI * freq / sr;
            let coeff = 2.0 * omega.cos();
            let mut s1 = 0.0f32;
            let mut s2 = 0.0f32;
            for &x in &win {
                let s0 = x + coeff * s1 - s2;
                s2 = s1;
                s1 = s0;
            }
            let power = (s1 * s1 + s2 * s2 - coeff * s1 * s2).max(0.0);
            let mag = power.sqrt() / 110.0;
            // Tiz bantlara hafif yukselme ver ki sag taraf da canli dans etsin
            let tilt = 0.75 + ratio * 1.45;
            let val = (mag * gain * tilt).powf(0.72).clamp(0.0, 1.0);
            if val > self.bands[b] {
                self.bands[b] = self.bands[b] * 0.35 + val * 0.65; // hizli cikis
            } else {
                self.bands[b] = self.bands[b] * 0.80 + val * 0.20; // yumusak inis
            }
        }
        let bass_now = (self.bands[0] + self.bands[1] + self.bands[2] + self.bands[3]) * 0.25;
        self.bass = self.bass * 0.5 + bass_now * 0.5;
        Ok(())
    }
}

impl Drop for WasapiLoopback {
    fn drop(&mut self) {
        unsafe {
            if !self.audio_client.is_null() {
                let vtbl = *(self.audio_client as *const *const *const c_void);
                let stop_fn: extern "system" fn(*mut c_void) -> i32 = std::mem::transmute(*vtbl.add(11));
                let _ = stop_fn(self.audio_client);
            }
            com_release(self.capture_client);
            com_release(self.audio_client);
        }
    }
}

// === Renk Yardimcilari ===

fn hsv_to_rgb(h: f32, s: f32, v: f32) -> [u8; 3] {
    let h = h.rem_euclid(1.0) * 6.0;
    let i = h.floor() as i32;
    let f = h - i as f32;
    let p = v * (1.0 - s);
    let q = v * (1.0 - f * s);
    let t = v * (1.0 - (1.0 - f) * s);
    let (r, g, b) = match i % 6 {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    };
    [
        (r.clamp(0.0, 1.0) * 255.0) as u8,
        (g.clamp(0.0, 1.0) * 255.0) as u8,
        (b.clamp(0.0, 1.0) * 255.0) as u8,
    ]
}

fn lerp_rgb(a: [u8; 3], b: [u8; 3], t: f32) -> [u8; 3] {
    let t = t.clamp(0.0, 1.0);
    [
        (a[0] as f32 + (b[0] as f32 - a[0] as f32) * t) as u8,
        (a[1] as f32 + (b[1] as f32 - a[1] as f32) * t) as u8,
        (a[2] as f32 + (b[2] as f32 - a[2] as f32) * t) as u8,
    ]
}

fn add_rgb(base: [u8; 3], add: [u8; 3], alpha: f32) -> [u8; 3] {
    let a = alpha.clamp(0.0, 1.0);
    [
        (base[0] as f32 + add[0] as f32 * a).min(255.0) as u8,
        (base[1] as f32 + add[1] as f32 * a).min(255.0) as u8,
        (base[2] as f32 + add[2] as f32 * a).min(255.0) as u8,
    ]
}

fn scale_rgb(c: [u8; 3], f: f32) -> [u8; 3] {
    let f = f.clamp(0.0, 1.0);
    [
        (c[0] as f32 * f) as u8,
        (c[1] as f32 * f) as u8,
        (c[2] as f32 * f) as u8,
    ]
}

fn palette_color(pal: &str, t: f32, time_s: f32, c1: [u8; 3], c2: [u8; 3]) -> [u8; 3] {
    match pal {
        "fire" => {
            if t < 0.5 {
                lerp_rgb([255, 25, 0], [255, 145, 0], t * 2.0)
            } else {
                lerp_rgb([255, 145, 0], [255, 255, 130], (t - 0.5) * 2.0)
            }
        }
        "matrix" => lerp_rgb([0, 140, 45], [160, 255, 190], t),
        "rainbow" => hsv_to_rgb(t * 0.85 + time_s * 0.12, 1.0, 1.0),
        "custom" => lerp_rgb(c1, c2, t),
        _ => {
            // "neon": cyan -> mor -> pembe
            if t < 0.5 {
                lerp_rgb([0, 229, 255], [139, 92, 246], t * 2.0)
            } else {
                lerp_rgb([139, 92, 246], [255, 45, 149], (t - 0.5) * 2.0)
            }
        }
    }
}

// === HID -> Win32 VK Donusumu (Reaktif dalga efekti icin, hook kullanmaz) ===

fn hid_to_vk(hid: u8) -> Option<i32> {
    match hid {
        0x04..=0x1D => Some(0x41 + (hid - 0x04) as i32), // A..Z
        0x1E..=0x26 => Some(0x31 + (hid - 0x1E) as i32), // 1..9
        0x27 => Some(0x30),                              // 0
        0x28 => Some(0x0D),                              // Enter
        0x29 => Some(0x1B),                              // Esc
        0x2A => Some(0x08),                              // Backspace
        0x2B => Some(0x09),                              // Tab
        0x2C => Some(0x20),                              // Space
        0x2D => Some(0xBD),                              // -
        0x2E => Some(0xBB),                              // =
        0x2F => Some(0xDB),                              // [
        0x30 => Some(0xDD),                              // ]
        0x31 => Some(0xDC),                              // \
        0x33 => Some(0xBA),                              // ;
        0x34 => Some(0xDE),                              // '
        0x35 => Some(0xC0),                              // `
        0x36 => Some(0xBC),                              // ,
        0x37 => Some(0xBE),                              // .
        0x38 => Some(0xBF),                              // /
        0x39 => Some(0x14),                              // Caps
        0x3A..=0x45 => Some(0x70 + (hid - 0x3A) as i32), // F1..F12
        0x46 => Some(0x2C),                              // PrtSc
        0x47 => Some(0x91),                              // ScrLk
        0x48 => Some(0x13),                              // Pause
        0x49 => Some(0x2D),                              // Ins
        0x4A => Some(0x24),                              // Home
        0x4B => Some(0x21),                              // PgUp
        0x4C => Some(0x2E),                              // Del
        0x4D => Some(0x23),                              // End
        0x4E => Some(0x22),                              // PgDn
        0x4F => Some(0x27),                              // Right
        0x50 => Some(0x25),                              // Left
        0x51 => Some(0x28),                              // Down
        0x52 => Some(0x26),                              // Up
        0x53 => Some(0x90),                              // NumLock
        0x54 => Some(0x6F),                              // Num /
        0x55 => Some(0x6A),                              // Num *
        0x56 => Some(0x6D),                              // Num -
        0x57 => Some(0x6B),                              // Num +
        0x59..=0x61 => Some(0x61 + (hid - 0x59) as i32), // Num 1..9
        0x62 => Some(0x60),                              // Num 0
        0x63 => Some(0x6E),                              // Num .
        0x65 => Some(0x5D),                              // Menu
        0xE0 => Some(0xA2),                              // LCtrl
        0xE1 => Some(0xA0),                              // LShift
        0xE2 => Some(0xA4),                              // LAlt
        0xE3 => Some(0x5B),                              // LWin
        0xE4 => Some(0xA3),                              // RCtrl
        0xE5 => Some(0xA1),                              // RShift
        0xE6 => Some(0xA5),                              // RAlt
        _ => None,
    }
}

struct Ripple {
    cx: f32,
    cy: f32,
    born: f32,
}

// === Ana Aurora Render & USB Akis Dongusu ===

fn aurora_loop() {
    unsafe {
        let _ = CoInitializeEx(null_mut(), 0); // COINIT_MULTITHREADED
    }

    let mut sys = SysMetrics::new();
    let mut screen: Option<ScreenSampler> = None;
    let mut audio: Option<WasapiLoopback> = None;
    let mut audio_retry_at = Instant::now() - Duration::from_secs(5);

    // Matrix yagmur kolon durumlari
    let mut drops = [0.0f32; 22];
    let mut drop_speeds = [1.0f32; 22];
    for c in 0..22 {
        drops[c] = ((c * 7) % 11) as f32 * 0.8;
        drop_speeds[c] = 3.2 + ((c * 13) % 7) as f32 * 0.45;
    }

    // Reaktif tus takip durumu
    let mut prev_down = [false; 132];
    let mut ripples: Vec<Ripple> = Vec::with_capacity(16);

    // Fiziksel koordinat tablosu (132 matris slotu)
    let mut key_pos = [(0.0f32, 0.0f32, false); 132];
    let mut key_vk: [Option<i32>; 132] = [None; 132];
    for k in W100_KEYS {
        let i = k.index as usize;
        if i < 132 {
            let nx = ((k.x as f32 + k.w as f32 * 0.5) - 15.0) / 851.0;
            let ny = ((k.y as f32 + k.h as f32 * 0.5) - 15.0) / 237.0;
            key_pos[i] = (nx.clamp(0.0, 1.0), ny.clamp(0.0, 1.0), true);
            key_vk[i] = hid_to_vk(k.hid_code);
        }
    }

    let start_t = Instant::now();
    let mut prev_t = start_t;
    let mut fps_count: u32 = 0;
    let mut fps_timer = Instant::now();
    let mut measured_fps: u8 = 0;

    while !AURORA_STOP.load(Ordering::SeqCst) {
        let frame_start = Instant::now();
        let dt = prev_t.elapsed().as_secs_f32().clamp(0.001, 0.1);
        prev_t = frame_start;
        let t = start_t.elapsed().as_secs_f32();

        let cfg = get_config();
        let speed_mul = cfg.speed as f32 / 100.0;

        // 1) Gerekli kaynaklari yonet (WASAPI / GDI)
        let need_audio = cfg.base_mode == "audio_bars" || cfg.base_mode == "audio_wave";
        if need_audio {
            if audio.is_none() && Instant::now() >= audio_retry_at {
                audio = WasapiLoopback::open();
                if audio.is_none() {
                    audio_retry_at = Instant::now() + Duration::from_secs(2);
                }
            }
            if let Some(ref mut a) = audio {
                if a.poll(cfg.audio_gain as f32 / 100.0).is_err() {
                    audio = None;
                    audio_retry_at = Instant::now() + Duration::from_secs(1);
                }
            }
        } else if audio.is_some() {
            audio = None;
        }

        let need_screen = cfg.base_mode == "ambilight";
        if need_screen {
            if screen.is_none() {
                screen = ScreenSampler::new();
            }
        } else if screen.is_some() {
            screen = None;
        }

        if cfg.sys_bar != "off" {
            sys.poll();
        }

        // 2) Arka plan (Base Layer) olustur
        let mut buf = [[0u8; 3]; 132];
        match cfg.base_mode.as_str() {
            "audio_bars" => {
                let bands = audio.as_ref().map(|a| a.bands).unwrap_or([0.0; 22]);
                for idx in 0..132 {
                    let row = idx / 22; // 0 = en ust, 5 = en alt
                    let col = idx % 22;
                    let level = bands[col] * 6.0; // 0..6 satir yuksekligi
                    let row_from_bot = (5 - row) as f32; // 0 = en alt, 5 = en ust
                    let fill = (level - row_from_bot).clamp(0.0, 1.0);
                    if fill > 0.02 {
                        let base_c = palette_color(
                            &cfg.audio_palette,
                            (row_from_bot / 5.0 * 0.65 + col as f32 / 21.0 * 0.35).clamp(0.0, 1.0),
                            t,
                            cfg.color1,
                            cfg.color2,
                        );
                        buf[idx] = scale_rgb(base_c, fill);
                    } else {
                        // Cok hafif dip pariltisi
                        let dim = palette_color(&cfg.audio_palette, col as f32 / 21.0, t, cfg.color1, cfg.color2);
                        buf[idx] = scale_rgb(dim, 0.06);
                    }
                }
            }
            "audio_wave" => {
                let (bands, bass) = audio
                    .as_ref()
                    .map(|a| (a.bands, a.bass))
                    .unwrap_or(([0.0; 22], 0.0));
                for idx in 0..132 {
                    let (nx, ny, _) = key_pos[idx];
                    let col = idx % 22;
                    let energy = (bands[col] * 0.7 + bass * 0.55).clamp(0.0, 1.0);
                    let wave = 0.5 + 0.5 * ((nx * 6.0 - t * 2.5 * speed_mul + ny * 2.0).sin());
                    let c = palette_color(
                        &cfg.audio_palette,
                        (nx * 0.8 + wave * 0.2).clamp(0.0, 1.0),
                        t,
                        cfg.color1,
                        cfg.color2,
                    );
                    let intensity = (0.12 + energy * 0.88).clamp(0.0, 1.0);
                    buf[idx] = scale_rgb(c, intensity);
                }
            }
            "ambilight" => {
                if let Some(ref mut sc) = screen {
                    buf = sc.sample(cfg.ambilight_sat as f32 / 100.0);
                }
            }
            "plasma" => {
                // Kuzey Isiklari (Aurora Borealis) organik plazma
                let tt = t * 1.15 * speed_mul;
                for idx in 0..132 {
                    let (nx, ny, _) = key_pos[idx];
                    let v1 = (nx * 5.2 + tt).sin();
                    let v2 = (ny * 4.5 - tt * 0.7).cos();
                    let v3 = ((nx * 4.0 + ny * 3.0) + tt * 0.9).sin();
                    let v4 = (((nx - 0.5).powi(2) + (ny - 0.5).powi(2)).sqrt() * 8.0 - tt * 1.2).sin();
                    let mix = ((v1 + v2 + v3 + v4) * 0.25 + 1.0) * 0.5; // 0..1
                    // Aurora renk gecisi: zumrut -> cyan -> mor -> pembe
                    let c = if mix < 0.33 {
                        lerp_rgb([16, 185, 129], [6, 182, 212], mix * 3.0)
                    } else if mix < 0.66 {
                        lerp_rgb([6, 182, 212], [139, 92, 246], (mix - 0.33) * 3.0)
                    } else {
                        lerp_rgb([139, 92, 246], [236, 72, 153], (mix - 0.66) * 3.0)
                    };
                    buf[idx] = c;
                }
            }
            "rainbow" => {
                let tt = t * 0.32 * speed_mul;
                for idx in 0..132 {
                    let (nx, ny, _) = key_pos[idx];
                    buf[idx] = hsv_to_rgb(nx * 0.95 + ny * 0.25 - tt, 1.0, 1.0);
                }
            }
            "matrix" => {
                for c in 0..22 {
                    drops[c] += dt * drop_speeds[c] * speed_mul;
                    if drops[c] > 11.5 {
                        drops[c] = -((c as f32 * 0.7) % 3.0);
                    }
                }
                for idx in 0..132 {
                    let row = (idx / 22) as f32;
                    let col = idx % 22;
                    let dist = drops[col] - row;
                    if dist >= 0.0 && dist < 4.2 {
                        if dist < 0.85 {
                            buf[idx] = lerp_rgb([230, 255, 240], cfg.color1, 0.35);
                        } else {
                            let fade = (1.0 - (dist - 0.85) / 3.35).powf(1.5);
                            buf[idx] = scale_rgb(cfg.color1, fade);
                        }
                    } else {
                        buf[idx] = scale_rgb(cfg.color1, 0.03);
                    }
                }
            }
            "fire" => {
                let tt = t * 3.8 * speed_mul;
                for idx in 0..132 {
                    let (nx, ny, _) = key_pos[idx];
                    let heat_base = ny; // altta daha sicak (1.0), ustte soguk (0.0)
                    let flicker = 0.5
                        + 0.3 * (nx * 14.0 + tt * 1.4).sin()
                        + 0.2 * (nx * 23.0 - tt * 2.1 + ny * 5.0).cos();
                    let h = (heat_base * 0.75 + flicker * 0.45 - 0.15).clamp(0.0, 1.0);
                    buf[idx] = if h < 0.35 {
                        lerp_rgb([25, 0, 0], [220, 30, 0], h / 0.35)
                    } else if h < 0.72 {
                        lerp_rgb([220, 30, 0], [255, 140, 0], (h - 0.35) / 0.37)
                    } else {
                        lerp_rgb([255, 140, 0], [255, 245, 160], (h - 0.72) / 0.28)
                    };
                }
            }
            "breathing" => {
                let phase = 0.5 - 0.5 * (t * 1.6 * speed_mul).cos();
                let c = lerp_rgb(cfg.color1, cfg.color2, phase);
                let glow = 0.25 + 0.75 * (0.5 + 0.5 * (t * 0.8 * speed_mul).sin());
                let final_c = scale_rgb(c, glow);
                for slot in &mut buf {
                    *slot = final_c;
                }
            }
            "solid" => {
                for slot in &mut buf {
                    *slot = cfg.color1;
                }
            }
            _ => {
                // "off": siyah taban, sadece ust katmanlar parlar
            }
        }

        // 3) Ust Katman 1: Basilan Tus Dalga Efekti (Reactive Ripple)
        if cfg.reactive_overlay {
            unsafe {
                for i in 0..132 {
                    if let Some(vk) = key_vk[i] {
                        let down = (GetAsyncKeyState(vk) as u16 & 0x8000) != 0;
                        if down && !prev_down[i] {
                            let (cx, cy, valid) = key_pos[i];
                            if valid {
                                if ripples.len() >= 16 {
                                    ripples.remove(0);
                                }
                                ripples.push(Ripple { cx, cy, born: t });
                            }
                        }
                        prev_down[i] = down;
                    }
                }
            }
            ripples.retain(|r| t - r.born < 0.55);
            if !ripples.is_empty() {
                for idx in 0..132 {
                    let (nx, ny, valid) = key_pos[idx];
                    if !valid {
                        continue;
                    }
                    let mut boost = 0.0f32;
                    for r in &ripples {
                        let age = t - r.born; // 0..0.55
                        let radius = age * 0.85;
                        let dx = nx - r.cx;
                        let dy = (ny - r.cy) * 0.35; // klavye en/boy orani
                        let dist = (dx * dx + dy * dy).sqrt();
                        // Hem basilan tusta parlak merkez hem de yayilan halka
                        let ring = (1.0 - (dist - radius).abs() / 0.11).clamp(0.0, 1.0);
                        let fade = (1.0 - age / 0.55).powf(1.3);
                        boost = (boost + ring * fade).min(1.0);
                    }
                    if boost > 0.02 {
                        buf[idx] = add_rgb(buf[idx], cfg.reactive_color, boost);
                    }
                }
            }
        }

        // 4) Ust Katman 2: Oyun Tuslari Sabit Vurgu (WASD / FPS / MOBA)
        let game_keys: &[usize] = match cfg.gaming_preset.as_str() {
            "wasd" => &[46, 68, 69, 70],
            "fps" => &[46, 68, 69, 70, 45, 47, 48, 71, 92, 23, 24, 25, 26, 88, 110, 116],
            "moba" => &[45, 46, 47, 48, 70, 71, 23, 24, 25, 26, 27, 28, 94],
            _ => &[],
        };
        for &idx in game_keys {
            buf[idx] = cfg.gaming_color;
        }

        // 5) Ust Katman 3: F1-F12 Canli CPU / RAM Bari
        if cfg.sys_bar == "cpu" || cfg.sys_bar == "ram" {
            let pct = if cfg.sys_bar == "cpu" { sys.cpu_pct } else { sys.ram_pct };
            const F_KEYS: [usize; 12] = [2, 3, 4, 5, 7, 8, 9, 10, 11, 12, 13, 14];
            let filled = (pct / 100.0) * 12.0;
            for (k_i, &idx) in F_KEYS.iter().enumerate() {
                let frac = (filled - k_i as f32).clamp(0.0, 1.0);
                if frac > 0.02 {
                    let ratio = k_i as f32 / 11.0;
                    let c = if ratio < 0.5 {
                        lerp_rgb([34, 211, 102], [250, 204, 21], ratio * 2.0)
                    } else {
                        lerp_rgb([250, 204, 21], [239, 44, 44], (ratio - 0.5) * 2.0)
                    };
                    buf[idx] = scale_rgb(c, 0.25 + frac * 0.75);
                } else {
                    buf[idx] = [14, 18, 28];
                }
            }
        }

        // 6) Ust Katman 4: Kisayol & Caps Lock Gostergesi
        if cfg.shortcut_overlay {
            unsafe {
                let caps_on = (GetKeyState(0x14) & 1) != 0;
                if caps_on {
                    let pulse = 0.45 + 0.55 * (t * 6.5).sin().abs();
                    buf[66] = scale_rgb(cfg.caps_color, pulse);
                }
                let ctrl = (GetAsyncKeyState(0x11) as u16 & 0x8000) != 0;
                let alt = (GetAsyncKeyState(0x12) as u16 & 0x8000) != 0;
                let win = ((GetAsyncKeyState(0x5B) as u16 | GetAsyncKeyState(0x5C) as u16) & 0x8000) != 0;
                if ctrl {
                    for &idx in &[110, 123, 92, 93, 91, 90, 68, 69, 71, 46, 49, 48] {
                        buf[idx] = [56, 220, 255];
                    }
                } else if alt {
                    for &idx in &[112, 120, 44, 5] {
                        buf[idx] = [255, 185, 30];
                    }
                } else if win {
                    for &idx in &[111, 76, 70, 47, 48, 93, 44] {
                        buf[idx] = [96, 165, 250];
                    }
                }
            }
        }

        // 7) Genel parlaklik olcegi
        let master = cfg.brightness as f32 / 100.0;
        if master < 0.99 {
            for slot in &mut buf {
                *slot = scale_rgb(*slot, master);
            }
        }

        // 8) USB uzerinden klavyenin RAM'ine gonder (~3 ms)
        let mut send_err = String::new();
        match hid::send_live_rgb_frame(&buf) {
            Ok(true) => {
                fps_count += 1;
            }
            Ok(false) => {}
            Err(e) => {
                send_err = e;
                thread::sleep(Duration::from_millis(250));
            }
        }

        if fps_timer.elapsed() >= Duration::from_secs(1) {
            measured_fps = fps_count.min(255) as u8;
            fps_count = 0;
            fps_timer = Instant::now();
        }

        // Onizleme durumunu guncelle
        if let Ok(mut st) = status_store().try_lock() {
            st.running = true;
            st.frames = buf;
            st.audio_ok = audio.is_some();
            st.audio_peak = audio.as_ref().map(|a| (a.peak * 100.0) as u8).unwrap_or(0);
            st.cpu_pct = sys.cpu_pct.round() as u8;
            st.ram_pct = sys.ram_pct.round() as u8;
            st.actual_fps = measured_fps;
            if !send_err.is_empty() {
                st.last_err = send_err;
            } else {
                st.last_err.clear();
            }
        }

        // Hedef FPS'e gore kalan sure kadar uyu
        let target_ms = (1000u64 / (cfg.fps.max(10) as u64)).max(22);
        let spent = frame_start.elapsed();
        let target = Duration::from_millis(target_ms);
        if spent < target {
            thread::sleep(target - spent);
        }
    }

    // Temiz cikis: ses/ekran kaynaklarini kapat ve klavyeyi normal isigina dondur (0x17 OUT)
    drop(audio);
    drop(screen);
    hid::exit_live_rgb();

    if let Ok(mut st) = status_store().lock() {
        st.running = false;
        st.actual_fps = 0;
    }
    AURORA_RUNNING.store(false, Ordering::SeqCst);

    unsafe {
        CoUninitialize();
    }
}

// === JSON Serilestirme (UI onizleme & kontrol icin) ===

pub fn status_to_json() -> String {
    let st = get_status();
    let c = &st.config;
    let mut s = String::with_capacity(2400);
    s.push_str("{\"ok\":true,\"running\":");
    s.push_str(if st.running { "true" } else { "false" });
    s.push_str(",\"audioOk\":");
    s.push_str(if st.audio_ok { "true" } else { "false" });
    s.push_str(&format!(
        ",\"audioPeak\":{},\"cpuPct\":{},\"ramPct\":{},\"actualFps\":{}",
        st.audio_peak, st.cpu_pct, st.ram_pct, st.actual_fps
    ));
    s.push_str(",\"lastErr\":\"");
    for ch in st.last_err.chars() {
        match ch {
            '\\' => s.push_str("\\\\"),
            '"' => s.push_str("\\\""),
            '\n' | '\r' => s.push(' '),
            _ => s.push(ch),
        }
    }
    s.push_str(&format!(
        "\",\"config\":{{\"enabled\":{},\"baseMode\":\"{}\",\"fps\":{},\"brightness\":{},\"speed\":{},\"color1\":[{},{},{}],\"color2\":[{},{},{}],\"audioPalette\":\"{}\",\"audioGain\":{},\"ambilightSat\":{},\"sysBar\":\"{}\",\"gamingPreset\":\"{}\",\"gamingColor\":[{},{},{}],\"shortcutOverlay\":{},\"capsColor\":[{},{},{}],\"reactiveOverlay\":{},\"reactiveColor\":[{},{},{}]}}",
        c.enabled,
        c.base_mode,
        c.fps,
        c.brightness,
        c.speed,
        c.color1[0], c.color1[1], c.color1[2],
        c.color2[0], c.color2[1], c.color2[2],
        c.audio_palette,
        c.audio_gain,
        c.ambilight_sat,
        c.sys_bar,
        c.gaming_preset,
        c.gaming_color[0], c.gaming_color[1], c.gaming_color[2],
        c.shortcut_overlay,
        c.caps_color[0], c.caps_color[1], c.caps_color[2],
        c.reactive_overlay,
        c.reactive_color[0], c.reactive_color[1], c.reactive_color[2],
    ));
    s.push_str(",\"colors\":[");
    for (i, rgb) in st.frames.iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        s.push_str(&format!("[{},{},{}]", rgb[0], rgb[1], rgb[2]));
    }
    s.push_str("]}");
    s
}
