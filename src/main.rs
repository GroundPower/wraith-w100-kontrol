// Wraith W100 Kontrol Merkezi (Saf Rust)
// - Parametresiz acildiginda sistem tepsisine yerlesir ve Kontrol Merkezi penceresini acar.
// - --tepsi ile (Windows baslangicinda) hic pencere acmadan sessizce tepside baslar.
// - --durum / --profil <1..4> ile terminalden tek seferlik kontrol edilebilir.

#![windows_subsystem = "windows"]

mod aurora;
mod config;
mod hid;
mod layout;
mod process;
mod server;
mod tray;
mod updater;

use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use config::{config_path, Config, RuleMode, SwitchMode};
use tray::{AppState, TRAY_CLASS_NAME, WM_APP_EXIT_APP, WM_APP_OPEN_UI, WM_APP_UPDATE_UI};

const ERROR_ALREADY_EXISTS: u32 = 183;
const ATTACH_PARENT_PROCESS: u32 = 0xFFFF_FFFF;

#[link(name = "kernel32")]
extern "system" {
    fn CreateMutexW(lp_mutex_attributes: *mut c_void, b_initial_owner: i32, lp_name: *const u16) -> *mut c_void;
    fn GetLastError() -> u32;
    fn CloseHandle(h_object: *mut c_void) -> i32;
    fn AttachConsole(dw_process_id: u32) -> i32;
}

#[link(name = "user32")]
extern "system" {
    fn AllowSetForegroundWindow(dw_process_id: u32) -> i32;
}

enum RunAction {
    Exit(i32),
    Tray { open_ui: bool },
}

fn parse_args() -> RunAction {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        return RunAction::Tray { open_ui: true };
    }
    if args[0] == "--tepsi" || args[0] == "--tray" {
        return RunAction::Tray { open_ui: false };
    }

    unsafe {
        AttachConsole(ATTACH_PARENT_PROCESS);
    }

    match args[0].as_str() {
        "--durum" | "-d" => match hid::get_profile() {
            Ok(p) => {
                println!("Wraith W100 aktif profil: {}", p);
                RunAction::Exit(0)
            }
            Err(e) => {
                eprintln!("Hata: {}", e);
                RunAction::Exit(1)
            }
        },
        "--profil" | "-p" => {
            let Some(num_str) = args.get(1) else {
                eprintln!("Kullanim: wraith-profil.exe --profil <1|2|3|4>");
                return RunAction::Exit(2);
            };
            let Ok(p) = num_str.parse::<u8>() else {
                eprintln!("Gecersiz profil numarasi: {}", num_str);
                return RunAction::Exit(2);
            };
            match hid::set_profile(p) {
                Ok(()) => {
                    println!("Wraith W100 -> Profil {} ayarlandi.", p);
                    RunAction::Exit(0)
                }
                Err(e) => {
                    eprintln!("Hata: {}", e);
                    RunAction::Exit(1)
                }
            }
        }
        "--snapshot" => match hid::read_full_snapshot() {
            Ok(s) => {
                println!(
                    "Profil={} | Poll={}000Hz | MaxTravel={:.2}mm | Tus={} | RGB_Mode={} | SOCD={}",
                    s.profile,
                    s.poll_rate,
                    s.max_travel as f32 / 100.0,
                    s.triggers.len(),
                    s.light.mode,
                    s.socd.power
                );
                RunAction::Exit(0)
            }
            Err(e) => {
                eprintln!("Hata: {}", e);
                RunAction::Exit(1)
            }
        },
        "--yardim" | "-h" | "--help" => {
            println!("Wraith W100 Kontrol Merkezi (Rust)");
            println!("  (parametresiz)     Tepsi + Kontrol Merkezi penceresini acar");
            println!("  --tepsi            Pencere acmadan sessizce tepside baslar");
            println!("  --durum            Klavyedeki aktif profili gosterir");
            println!("  --profil <1..4>    Belirtilen profile gecer");
            println!("  --snapshot         Klavyenin tum mevcut ayar ozetini okur");
            RunAction::Exit(0)
        }
        other => {
            eprintln!("Bilinmeyen parametre: {} (--yardim yazin)", other);
            RunAction::Exit(2)
        }
    }
}

fn detect_desired_profile(cfg: &Config) -> (u8, String) {
    // 1) Once "On Planda" kurallarini (veya genel mod OnPlanda ise Genel kurallari) kontrol et.
    // Boylece bir oyun arka planda acikken bile Chrome/VS Code/Discord gibi bir programa Alt+Tab
    // yapinca o programin profiline gecer, oyuna donunce tekrar oyun profiline doner.
    if let Some(fg) = process::foreground_exe() {
        for rule in &cfg.oyunlar {
            let is_fg_rule = match rule.mode {
                RuleMode::OnPlanda => true,
                RuleMode::Genel => cfg.mod_turu == SwitchMode::OnPlanda,
                RuleMode::Acikken => false,
            };
            if is_fg_rule && fg == rule.exe_name {
                return (rule.profile, pretty_name(&rule.exe_name));
            }
        }
    }

    // 2) Ardindan "Acikken" kurallarini (veya genel mod OyunAcikken ise Genel kurallari) kontrol et.
    let need_running = cfg.oyunlar.iter().any(|r| {
        r.mode == RuleMode::Acikken || (r.mode == RuleMode::Genel && cfg.mod_turu == SwitchMode::OyunAcikken)
    });
    if need_running {
        let running = process::list_running_exes();
        for rule in &cfg.oyunlar {
            let is_run_rule = match rule.mode {
                RuleMode::Acikken => true,
                RuleMode::Genel => cfg.mod_turu == SwitchMode::OyunAcikken,
                RuleMode::OnPlanda => false,
            };
            if is_run_rule && running.contains(&rule.exe_name) {
                return (rule.profile, pretty_name(&rule.exe_name));
            }
        }
    }

    (cfg.masaustu_profil, "Masaüstü".to_string())
}

fn pretty_name(exe: &str) -> String {
    match exe {
        "valorant-win64-shipping.exe" => "Valorant".into(),
        "project8.exe" | "deadlock.exe" => "Deadlock".into(),
        s if s.starts_with("rainbowsix") => "Rainbow Six".into(),
        s if s.starts_with("r5apex") => "Apex Legends".into(),
        "cs2.exe" => "CS2".into(),
        "league of legends.exe" => "LoL".into(),
        "chrome.exe" => "Chrome".into(),
        "msedge.exe" => "Edge".into(),
        "firefox.exe" => "Firefox".into(),
        "opera.exe" => "Opera".into(),
        "brave.exe" => "Brave".into(),
        "discord.exe" => "Discord".into(),
        "spotify.exe" => "Spotify".into(),
        "code.exe" => "VS Code".into(),
        "obs64.exe" => "OBS".into(),
        "photoshop.exe" => "Photoshop".into(),
        "adobe premiere pro.exe" => "Premiere Pro".into(),
        "afterfx.exe" => "After Effects".into(),
        "excel.exe" => "Excel".into(),
        "winword.exe" => "Word".into(),
        "foobar2000.exe" => "foobar2000".into(),
        other => other.trim_end_matches(".exe").to_string(),
    }
}

fn main() {
    let open_ui = match parse_args() {
        RunAction::Exit(code) => std::process::exit(code),
        RunAction::Tray { open_ui } => open_ui,
    };

    // Tek kopya kilidi: zaten calisiyorsa acik olan kopyaya "pencereyi ac" mesaji gonder
    let mutex = unsafe {
        let name = tray::to_wide("Global\\WraithW100ProfilSingleInstance");
        let h = CreateMutexW(null_mut(), 1, name.as_ptr());
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if open_ui {
                let cls = tray::to_wide(TRAY_CLASS_NAME);
                let existing = tray::FindWindowW(cls.as_ptr(), null());
                if !existing.is_null() {
                    AllowSetForegroundWindow(0xFFFF_FFFF);
                    tray::PostMessageW(existing, WM_APP_OPEN_UI, 0, 0);
                }
            }
            if !h.is_null() {
                CloseHandle(h);
            }
            return;
        }
        h
    };

    let cfg = Config::load_or_create(&config_path());
    if (1..=4).contains(&cfg.baslangic_profil) {
        let _ = hid::set_profile(cfg.baslangic_profil);
    }
    let _ = aurora::set_config(cfg.aurora.clone());
    let initial_profile = hid::get_profile().ok();

    let state = Arc::new(Mutex::new(AppState {
        cfg,
        active_profile: initial_profile,
        active_reason: if initial_profile.is_some() {
            "Hazır".to_string()
        } else {
            "Klavye bekleniyor".to_string()
        },
        last_auto_target: None,
        manual_override: false,
        running: true,
        server_port: 0,
    }));

    let hwnd_holder = Arc::new(Mutex::new(0usize));
    let port = server::start_server(Arc::clone(&state), Arc::clone(&hwnd_holder));
    state.lock().unwrap().server_port = port;

    let watcher_state = Arc::clone(&state);
    let hwnd_holder_ready = Arc::clone(&hwnd_holder);

    tray::run_tray_loop(state, move |hwnd_usize| {
        *hwnd_holder_ready.lock().unwrap() = hwnd_usize;

        if open_ui {
            tray::open_control_center(port);
        }

        // Arka plan GitHub otomatik guncelleme takip thread'i (baslangictan 12 sn sonra, sonra 4 saatte bir)
        let upd_state = Arc::clone(&watcher_state);
        thread::spawn(move || {
            thread::sleep(Duration::from_secs(12));
            loop {
                let (running, auto_upd, reason) = {
                    let st = upd_state.lock().unwrap();
                    (st.running, st.cfg.oto_guncelle, st.active_reason.clone())
                };
                if !running {
                    break;
                }
                let info = updater::check_now();
                unsafe {
                    tray::PostMessageW(hwnd_usize as *mut c_void, WM_APP_UPDATE_UI, 0, 0);
                }
                // Oyundayken bolmez: sadece masaustundeyken otomatik indirip kurar
                let on_desktop = reason == "Masaüstü" || reason == "Hazır" || reason == "Bağlandı" || reason == "Klavye bekleniyor";
                if info.available && auto_upd && on_desktop {
                    if updater::install_update(false).is_ok() {
                        unsafe {
                            tray::PostMessageW(hwnd_usize as *mut c_void, WM_APP_EXIT_APP, 0, 0);
                        }
                        break;
                    }
                }
                // 4 saat bekle (15 sn'lik adimlarla ki cikista hemen bitsin)
                for _ in 0..960 {
                    if !upd_state.lock().unwrap().running {
                        return;
                    }
                    thread::sleep(Duration::from_secs(15));
                }
            }
        });

        // Arka plan oyun takip thread'i
        thread::spawn(move || {
            // Alt+Tab ortasinda veya kisa pencere gecislerinde klavyenin gidip gelmesini onlemek icin
            // yeni hedefin kisa sure kararli kalmasini (debounce) bekler.
            let mut pending_target: Option<u8> = None;
            let mut pending_ticks: u8 = 0;

            loop {
                let (running, cfg_snap, cur_prof, last_target, manual_override) = {
                    let st = watcher_state.lock().unwrap();
                    (
                        st.running,
                        st.cfg.clone(),
                        st.active_profile,
                        st.last_auto_target,
                        st.manual_override,
                    )
                };
                if !running {
                    break;
                }

                if cur_prof.is_none() {
                    if let Ok(p) = hid::get_profile() {
                        let mut st = watcher_state.lock().unwrap();
                        st.active_profile = Some(p);
                        st.active_reason = "Bağlandı".to_string();
                        drop(st);
                        unsafe {
                            tray::PostMessageW(hwnd_usize as *mut c_void, WM_APP_UPDATE_UI, 0, 0);
                        }
                    }
                }

                if cfg_snap.otomatik {
                    // Alt veya Win basiliyken (Alt+Tab / Win+Tab sirasinda) profil degistirme!
                    if process::is_window_switch_key_held() {
                        pending_target = None;
                        pending_ticks = 0;
                        thread::sleep(Duration::from_millis(250));
                        continue;
                    }

                    let (target, reason) = detect_desired_profile(&cfg_snap);
                    let target_changed = last_target != Some(target);
                    let should_apply = if manual_override && !target_changed {
                        false
                    } else {
                        cur_prof != Some(target) || target_changed
                    };

                    if should_apply && cur_prof != Some(target) {
                        // Profil degisimi gerekiyorsa en az 2 ardarda kontrol boyunca hedef sabit kalsin
                        if pending_target == Some(target) {
                            pending_ticks = pending_ticks.saturating_add(1);
                        } else {
                            pending_target = Some(target);
                            pending_ticks = 1;
                        }
                        if pending_ticks < 2 {
                            thread::sleep(Duration::from_millis(cfg_snap.kontrol_ms.min(450)));
                            continue;
                        }
                    } else {
                        pending_target = None;
                        pending_ticks = 0;
                    }

                    if should_apply {
                        let mut need_ui_refresh = false;
                        if cur_prof != Some(target) {
                            match hid::set_profile(target) {
                                Ok(()) => {
                                    let mut st = watcher_state.lock().unwrap();
                                    st.active_profile = Some(target);
                                    st.active_reason = reason;
                                    st.last_auto_target = Some(target);
                                    st.manual_override = false;
                                    need_ui_refresh = true;
                                    pending_target = None;
                                    pending_ticks = 0;
                                }
                                Err(_) => {
                                    let mut st = watcher_state.lock().unwrap();
                                    if st.active_profile.is_some() {
                                        st.active_profile = None;
                                        st.active_reason = "Klavye bağlı değil".to_string();
                                        need_ui_refresh = true;
                                    }
                                }
                            }
                        } else {
                            let mut st = watcher_state.lock().unwrap();
                            if st.active_reason != reason || st.last_auto_target != Some(target) {
                                st.active_reason = reason;
                                st.last_auto_target = Some(target);
                                st.manual_override = false;
                                need_ui_refresh = true;
                            }
                        }

                        if need_ui_refresh {
                            unsafe {
                                tray::PostMessageW(hwnd_usize as *mut c_void, WM_APP_UPDATE_UI, 0, 0);
                            }
                        }
                    }
                }

                thread::sleep(Duration::from_millis(cfg_snap.kontrol_ms));
            }
        });
    });

    unsafe {
        if !mutex.is_null() {
            CloseHandle(mutex);
        }
    }
}
