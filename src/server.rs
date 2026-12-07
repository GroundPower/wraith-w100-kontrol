// Yerel HTTP API + gomulu UI sunucusu (sadece 127.0.0.1, sifir harici crate)

use std::collections::HashMap;
use std::ffi::c_void;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use crate::aurora;
use crate::config::{config_path, GameRule, RuleMode, SwitchMode};
use crate::hid::{self, LightState, SocdPair};
use crate::layout::{keys_json, W100_KEYS};
use crate::process;
use crate::tray::{self, AppState, WM_APP_EXIT_APP, WM_APP_UPDATE_UI};
use crate::updater;

const INDEX_HTML: &str = include_str!("../ui/index.html");

pub fn start_server(state: Arc<Mutex<AppState>>, hwnd_holder: Arc<Mutex<usize>>) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("127.0.0.1 bind failed");
    let port = listener.local_addr().unwrap().port();

    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let st = Arc::clone(&state);
            let hh = Arc::clone(&hwnd_holder);
            thread::spawn(move || {
                handle_client(stream, st, hh);
            });
        }
    });

    port
}

fn notify_tray(hwnd_holder: &Arc<Mutex<usize>>) {
    if let Ok(g) = hwnd_holder.lock() {
        let hwnd = *g;
        if hwnd != 0 {
            unsafe {
                tray::PostMessageW(hwnd as *mut c_void, WM_APP_UPDATE_UI, 0, 0);
            }
        }
    }
}

fn handle_client(mut stream: TcpStream, state: Arc<Mutex<AppState>>, hwnd_holder: Arc<Mutex<usize>>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let mut raw = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];

    let header_end = loop {
        match stream.read(&mut chunk) {
            Ok(0) => return,
            Ok(n) => {
                raw.extend_from_slice(&chunk[..n]);
                if let Some(pos) = find_subseq(&raw, b"\r\n\r\n") {
                    break pos;
                }
                if raw.len() > 65536 {
                    return;
                }
            }
            Err(_) => return,
        }
    };

    let header_str = String::from_utf8_lossy(&raw[..header_end]).to_string();
    let mut lines = header_str.lines();
    let Some(req_line) = lines.next() else { return };
    let parts: Vec<&str> = req_line.split_whitespace().collect();
    if parts.len() < 2 {
        return;
    }
    let method = parts[0];
    let path_full = parts[1];
    let path = path_full.split('?').next().unwrap_or(path_full);

    let mut content_len: usize = 0;
    let mut origin_bad = false;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let kl = k.trim().to_ascii_lowercase();
            let vt = v.trim();
            if kl == "content-length" {
                content_len = vt.parse().unwrap_or(0).min(131072);
            } else if kl == "origin" {
                if !vt.starts_with("http://127.0.0.1:") && !vt.starts_with("http://localhost:") {
                    origin_bad = true;
                }
            }
        }
    }

    if origin_bad {
        send_response(&mut stream, "403 Forbidden", "application/json", r#"{"ok":false,"err":"Forbidden origin"}"#);
        return;
    }

    let body_start = header_end + 4;
    while raw.len() < body_start + content_len {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => raw.extend_from_slice(&chunk[..n]),
        }
    }
    let body = String::from_utf8_lossy(&raw[body_start..raw.len().min(body_start + content_len)]).to_string();

    if method == "GET" && path == "/" {
        send_response(&mut stream, "200 OK", "text/html; charset=utf-8", INDEX_HTML);
        return;
    }

    let resp = match (method, path) {
        ("GET", "/api/state") => api_state(&state),
        ("GET", "/api/live-status") => api_live_status(&state),
        ("GET", "/api/running") => api_running(),
        ("POST", "/api/browse-exe") => api_browse_exe(),
        ("GET", "/api/travel-test") => api_travel_live(),
        ("POST", "/api/travel-test") => api_travel_toggle(&body),
        ("POST", "/api/profile") => api_set_profile(&body, &state, &hwnd_holder),
        ("POST", "/api/trigger") => api_set_trigger(&body),
        ("POST", "/api/trigger/preset") => api_trigger_preset(&body),
        ("POST", "/api/trigger/reset") => api_reset_trigger(),
        ("POST", "/api/deadband") => api_set_deadband(&body),
        ("POST", "/api/pollrate") => api_set_pollrate(&body),
        ("POST", "/api/calibration") => api_calibration(&body),
        ("POST", "/api/light") => api_set_light(&body, &state, &hwnd_holder),
        ("GET", "/api/light/custom") => api_get_custom_light(path_full),
        ("POST", "/api/light/custom") => api_set_custom_light(&body, &state, &hwnd_holder),
        ("POST", "/api/light/copy-profile") => api_copy_light_profile(&body, &state, &hwnd_holder),
        ("GET", "/api/aurora") => aurora::status_to_json(),
        ("POST", "/api/aurora") => api_set_aurora(&body, &state, &hwnd_holder),
        ("POST", "/api/socd/power") => api_set_socd_power(&body),
        ("POST", "/api/socd/pairs") => api_set_socd_pairs(&body),
        ("POST", "/api/auto") => api_save_auto(&body, &state, &hwnd_holder),
        ("GET", "/api/system") => api_get_system(&state),
        ("POST", "/api/system") => api_set_system(&body, &state, &hwnd_holder),
        ("GET", "/api/update") => updater::info_to_json(&updater::get_info()),
        ("POST", "/api/update/check") => {
            let info = updater::check_now();
            notify_tray(&hwnd_holder);
            updater::info_to_json(&info)
        }
        ("POST", "/api/update/install") => api_install_update(&hwnd_holder),
        _ => r#"{"ok":false,"err":"Bulunamadı"}"#.to_string(),
    };

    send_response(&mut stream, "200 OK", "application/json; charset=utf-8", &resp);
}

fn find_subseq(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn send_response(stream: &mut TcpStream, status: &str, ctype: &str, body: &str) {
    let hdr = format!(
        "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        status,
        ctype,
        body.len()
    );
    let _ = stream.write_all(hdr.as_bytes());
    let _ = stream.write_all(body.as_bytes());
}

fn parse_form(body: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for pair in body.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            map.insert(url_decode(k), url_decode(v));
        }
    }
    map
}

fn url_decode(s: &str) -> String {
    let mut out = Vec::with_capacity(s.len());
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
        } else if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
            out.push(bytes[i]);
            i += 1;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).to_string()
}

fn json_esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 4);
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out
}

fn ok_json() -> String {
    r#"{"ok":true}"#.to_string()
}

fn api_live_status(state: &Arc<Mutex<AppState>>) -> String {
    let st = state.lock().unwrap();
    format!(
        r#"{{"ok":true,"profile":{},"reason":"{}","auto":{},"aurora":{}}}"#,
        st.active_profile.unwrap_or(0),
        json_esc(&st.active_reason),
        st.cfg.otomatik,
        aurora::is_running()
    )
}

fn err_json(msg: &str) -> String {
    format!(r#"{{"ok":false,"err":"{}"}}"#, json_esc(msg))
}

fn api_state(state: &Arc<Mutex<AppState>>) -> String {
    let snap = hid::read_full_snapshot();
    let (cfg, reason, startup) = {
        let mut st = state.lock().unwrap();
        if let Ok(ref s) = snap {
            st.active_profile = Some(s.profile);
        }
        (st.cfg.clone(), st.active_reason.clone(), tray::is_startup_enabled())
    };

    let mode_str = match cfg.mod_turu {
        SwitchMode::OyunAcikken => "oyun_acikken",
        SwitchMode::OnPlanda => "on_planda",
    };

    let mut games_j = String::from("[");
    for (i, g) in cfg.oyunlar.iter().enumerate() {
        if i > 0 { games_j.push(','); }
        games_j.push_str(&format!(
            r#"{{"exe":"{}","profile":{},"mode":"{}"}}"#,
            json_esc(&g.exe_name),
            g.profile,
            g.mode.as_str()
        ));
    }
    games_j.push(']');

    let auto_j = format!(
        r#"{{"otomatik":{},"mod":"{}","masaustuProfil":{},"kontrolMs":{},"startup":{},"reason":"{}","oyunlar":{}}}"#,
        cfg.otomatik,
        mode_str,
        cfg.masaustu_profil,
        cfg.kontrol_ms,
        startup,
        json_esc(&reason),
        games_j
    );

    match snap {
        Ok(s) => {
            let mut trig_j = String::from("[");
            for (i, t) in s.triggers.iter().enumerate() {
                if i > 0 { trig_j.push(','); }
                trig_j.push_str(&format!(
                    r#"{{"index":{},"mode":{},"travel":{},"press":{},"release":{}}}"#,
                    t.index, t.mode, t.travel, t.press, t.release
                ));
            }
            trig_j.push(']');

            let db_top_j: String = s.deadband_top.iter().map(|v| v.to_string()).collect::<Vec<_>>().join(",");
            let db_bot_j: String = s.deadband_bottom.iter().map(|v| v.to_string()).collect::<Vec<_>>().join(",");

            let l = s.light;
            let light_j = format!(
                r#"{{"mode":{},"brightness":{},"speed":{},"fgR":{},"fgG":{},"fgB":{},"bgR":{},"bgG":{},"bgB":{},"direction":{},"fullColor":{},"power":{}}}"#,
                l.mode, l.brightness, l.speed, l.fg_r, l.fg_g, l.fg_b, l.bg_r, l.bg_g, l.bg_b, l.direction, l.full_color, l.power
            );

            let mut pairs_j = String::from("[");
            for (i, p) in s.socd.pairs.iter().enumerate() {
                if i > 0 { pairs_j.push(','); }
                pairs_j.push_str(&format!(
                    r#"{{"enabled":{},"model":{},"key1Hid":{},"key2Hid":{}}}"#,
                    p.enabled, p.model, p.key1_hid, p.key2_hid
                ));
            }
            pairs_j.push(']');
            let socd_j = format!(r#"{{"power":{},"pairs":{}}}"#, s.socd.power, pairs_j);

            format!(
                r#"{{"ok":true,"connected":true,"profile":{},"pollRate":{},"maxTravel":{},"keys":{},"triggers":{},"deadbandTop":[{}],"deadbandBottom":[{}],"light":{},"socd":{},"auto":{}}}"#,
                s.profile, s.poll_rate, s.max_travel, keys_json(), trig_j, db_top_j, db_bot_j, light_j, socd_j, auto_j
            )
        }
        Err(e) => format!(
            r#"{{"ok":true,"connected":false,"err":"{}","keys":{},"auto":{}}}"#,
            json_esc(&e),
            keys_json(),
            auto_j
        ),
    }
}

fn api_running() -> String {
    let wins = process::list_open_windows();
    let win_items: Vec<String> = wins
        .iter()
        .map(|(exe, title)| {
            format!(
                r#"{{"exe":"{}","title":"{}"}}"#,
                json_esc(exe),
                json_esc(title)
            )
        })
        .collect();
    let mut list: Vec<String> = process::list_running_exes()
        .into_iter()
        .filter(|s| {
            !matches!(
                s.as_str(),
                "svchost.exe" | "system" | "registry" | "smss.exe" | "csrss.exe" | "wininit.exe"
                | "services.exe" | "lsass.exe" | "fontdrvhost.exe" | "dwm.exe" | "conhost.exe"
                | "runtimebroker.exe" | "searchhost.exe" | "sihost.exe" | "ctfmon.exe"
                | "taskhostw.exe" | "spoolsv.exe" | "wudfhost.exe" | "dllhost.exe"
                | "backgroundtaskhost.exe" | "audiodg.exe" | "explorer.exe" | "wraith-profil.exe"
            )
        })
        .collect();
    list.sort();
    let items: Vec<String> = list.iter().map(|s| format!(r#""{}""#, json_esc(s))).collect();
    format!(
        r#"{{"ok":true,"windows":[{}],"exes":[{}]}}"#,
        win_items.join(","),
        items.join(",")
    )
}

fn api_browse_exe() -> String {
    match process::browse_exe_file() {
        Some(exe) => format!(r#"{{"ok":true,"exe":"{}"}}"#, json_esc(&exe)),
        None => r#"{"ok":false,"cancelled":true}"#.to_string(),
    }
}

fn api_travel_live() -> String {
    let l = hid::travel_live_state();
    format!(
        r#"{{"ok":true,"active":{},"keyIndex":{},"travel":{},"seq":{}}}"#,
        l.active, l.key_index, l.travel, l.seq
    )
}

fn api_travel_toggle(body: &str) -> String {
    let f = parse_form(body);
    let active = f.get("active").map(|s| s == "1" || s == "true").unwrap_or(false);
    if active {
        match hid::start_travel_test() {
            Ok(()) => ok_json(),
            Err(e) => err_json(&e),
        }
    } else {
        hid::stop_travel_test();
        ok_json()
    }
}

fn api_set_profile(body: &str, state: &Arc<Mutex<AppState>>, hwnd_holder: &Arc<Mutex<usize>>) -> String {
    let f = parse_form(body);
    let p: u8 = f.get("profile").and_then(|s| s.parse().ok()).unwrap_or(0);
    match hid::set_profile(p) {
        Ok(()) => {
            {
                let mut st = state.lock().unwrap();
                st.active_profile = Some(p);
                st.active_reason = "Kontrol Merkezi".to_string();
                st.manual_override = true;
            }
            notify_tray(hwnd_holder);
            ok_json()
        }
        Err(e) => err_json(&e),
    }
}

fn api_set_trigger(body: &str) -> String {
    let f = parse_form(body);
    let indices: Vec<u8> = f
        .get("indices")
        .map(|s| s.split(',').filter_map(|x| x.trim().parse::<u8>().ok()).collect())
        .unwrap_or_default();
    let mode: u8 = f.get("mode").and_then(|s| s.parse().ok()).unwrap_or(0);
    let travel: u16 = f.get("travel").and_then(|s| s.parse().ok()).unwrap_or(150).clamp(10, 340);
    let press: u16 = f.get("press").and_then(|s| s.parse().ok()).unwrap_or(20).clamp(1, 200);
    let release: u16 = f.get("release").and_then(|s| s.parse().ok()).unwrap_or(20).clamp(1, 200);
    match hid::set_triggers(&indices, mode, travel, press, release) {
        Ok(()) => ok_json(),
        Err(e) => err_json(&e),
    }
}

fn api_trigger_preset(body: &str) -> String {
    let f = parse_form(body);
    let preset = f.get("preset").map(|s| s.as_str()).unwrap_or("");
    let all_idx: Vec<u8> = W100_KEYS.iter().map(|k| k.index).collect();
    match preset {
        "daily" => match hid::set_triggers(&all_idx, 0x00, 150, 20, 20) {
            Ok(()) => ok_json(),
            Err(e) => err_json(&e),
        },
        "fps" => {
            // Once tum tuslari 1.50 mm normal yap
            if let Err(e) = hid::set_triggers(&all_idx, 0x00, 150, 20, 20) {
                return err_json(&e);
            }
            std::thread::sleep(Duration::from_millis(20));
            // Aksiyon tuslari: Q E R F C 1 2 3 4 -> 0.90 mm normal
            let action_codes = ["KeyQ", "KeyE", "KeyR", "KeyF", "KeyC", "Digit1", "Digit2", "Digit3", "Digit4"];
            let action_idx: Vec<u8> = W100_KEYS
                .iter()
                .filter(|k| action_codes.contains(&k.code))
                .map(|k| k.index)
                .collect();
            if !action_idx.is_empty() {
                if let Err(e) = hid::set_triggers(&action_idx, 0x00, 90, 20, 20) {
                    return err_json(&e);
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            // WASD -> 0.30 mm + Rapid Trigger (Press 0.20 / Release 0.15)
            let wasd_codes = ["KeyW", "KeyA", "KeyS", "KeyD"];
            let wasd_idx: Vec<u8> = W100_KEYS
                .iter()
                .filter(|k| wasd_codes.contains(&k.code))
                .map(|k| k.index)
                .collect();
            match hid::set_triggers(&wasd_idx, 0x0D, 30, 20, 15) {
                Ok(()) => ok_json(),
                Err(e) => err_json(&e),
            }
        }
        _ => err_json("Bilinmeyen hazır ayar"),
    }
}

fn api_reset_trigger() -> String {
    match hid::reset_triggers() {
        Ok(()) => ok_json(),
        Err(e) => err_json(&e),
    }
}

fn api_set_deadband(body: &str) -> String {
    let f = parse_form(body);
    let top_val: u8 = f.get("top").and_then(|s| s.parse().ok()).unwrap_or(10).min(100);
    let bot_val: u8 = f.get("bottom").and_then(|s| s.parse().ok()).unwrap_or(15).min(100);
    let top = vec![top_val; 132];
    let bot = vec![bot_val; 132];
    match hid::set_dead_band(&top, &bot) {
        Ok(()) => ok_json(),
        Err(e) => err_json(&e),
    }
}

fn api_set_pollrate(body: &str) -> String {
    let f = parse_form(body);
    let rate: u8 = f.get("rate").and_then(|s| s.parse().ok()).unwrap_or(8);
    match hid::set_poll_rate(rate) {
        Ok(()) => ok_json(),
        Err(e) => err_json(&e),
    }
}

fn api_calibration(body: &str) -> String {
    let f = parse_form(body);
    let start = f.get("start").map(|s| s == "1" || s == "true").unwrap_or(false);
    match hid::set_calibration(start) {
        Ok(()) => ok_json(),
        Err(e) => err_json(&e),
    }
}

fn stop_aurora_for_onboard(state: &Arc<Mutex<AppState>>, hwnd_holder: &Arc<Mutex<usize>>) {
    if aurora::is_running() {
        aurora::stop();
        if let Ok(mut st) = state.lock() {
            st.cfg.aurora.enabled = false;
            let _ = st.cfg.save(&config_path());
        }
        notify_tray(hwnd_holder);
    }
}

fn api_set_light(body: &str, state: &Arc<Mutex<AppState>>, hwnd_holder: &Arc<Mutex<usize>>) -> String {
    stop_aurora_for_onboard(state, hwnd_holder);
    let f = parse_form(body);
    let g = |k: &str, d: u8| -> u8 { f.get(k).and_then(|s| s.parse().ok()).unwrap_or(d) };
    let st = LightState {
        mode: g("mode", 2),
        brightness: g("brightness", 4).min(4),
        speed: g("speed", 3).min(4),
        fg_r: g("fgR", 59),
        fg_g: g("fgG", 130),
        fg_b: g("fgB", 246),
        bg_r: g("bgR", 0),
        bg_g: g("bgG", 0),
        bg_b: g("bgB", 0),
        direction: g("direction", 0).min(5),
        full_color: g("fullColor", 1).min(1),
        power: g("power", 0).min(1),
    };
    match hid::set_light(&st) {
        Ok(()) => ok_json(),
        Err(e) => err_json(&e),
    }
}

fn api_get_custom_light(path_full: &str) -> String {
    let slot: u8 = path_full
        .split('?')
        .nth(1)
        .and_then(|q| parse_form(q).get("slot").and_then(|s| s.parse().ok()))
        .unwrap_or(0)
        .min(1);
    match hid::read_custom_light(slot) {
        Ok(cols) => {
            let mut arr = String::from("[");
            for (i, c) in cols.iter().enumerate() {
                if i > 0 { arr.push(','); }
                arr.push_str(&format!("[{},{},{}]", c[0], c[1], c[2]));
            }
            arr.push(']');
            format!(r#"{{"ok":true,"slot":{},"colors":{}}}"#, slot, arr)
        }
        Err(e) => err_json(&e),
    }
}

fn api_set_custom_light(body: &str, state: &Arc<Mutex<AppState>>, hwnd_holder: &Arc<Mutex<usize>>) -> String {
    stop_aurora_for_onboard(state, hwnd_holder);
    let f = parse_form(body);
    let slot: u8 = f.get("slot").and_then(|s| s.parse().ok()).unwrap_or(0).min(1);
    let activate = f.get("activate").map(|s| s == "1" || s == "true").unwrap_or(true);
    let br: u8 = f.get("brightness").and_then(|s| s.parse().ok()).unwrap_or(4).min(4);
    let mut colors = vec![[0u8; 3]; 132];
    // Format: "idx:RRGGBB,idx:RRGGBB,..."
    if let Some(raw) = f.get("colors") {
        for item in raw.split(',') {
            if let Some((idx_s, hex_s)) = item.split_once(':') {
                if let Ok(idx) = idx_s.trim().parse::<usize>() {
                    let h = hex_s.trim().trim_start_matches('#');
                    if idx < 132 && h.len() == 6 {
                        let r = u8::from_str_radix(&h[0..2], 16).unwrap_or(0);
                        let g = u8::from_str_radix(&h[2..4], 16).unwrap_or(0);
                        let b = u8::from_str_radix(&h[4..6], 16).unwrap_or(0);
                        colors[idx] = [r, g, b];
                    }
                }
            }
        }
    }
    match hid::set_custom_light(slot, &colors, if activate { Some(br) } else { None }) {
        Ok(()) => ok_json(),
        Err(e) => err_json(&e),
    }
}

fn api_copy_light_profile(body: &str, state: &Arc<Mutex<AppState>>, hwnd_holder: &Arc<Mutex<usize>>) -> String {
    stop_aurora_for_onboard(state, hwnd_holder);
    let f = parse_form(body);
    let target: u8 = f.get("target").and_then(|s| s.parse().ok()).unwrap_or(0);
    match hid::copy_light_to_profile(target) {
        Ok(orig) => format!(r#"{{"ok":true,"from":{},"to":{}}}"#, orig, target),
        Err(e) => err_json(&e),
    }
}

fn api_set_socd_power(body: &str) -> String {
    let f = parse_form(body);
    let enabled = f.get("enabled").map(|s| s == "1" || s == "true").unwrap_or(false);
    match hid::set_socd_power(enabled) {
        Ok(()) => ok_json(),
        Err(e) => err_json(&e),
    }
}

fn api_set_socd_pairs(body: &str) -> String {
    let f = parse_form(body);
    let mut pairs = Vec::new();
    if let Some(raw) = f.get("pairs") {
        for item in raw.split(',') {
            let ps: Vec<&str> = item.split(':').collect();
            if ps.len() == 4 {
                let en = ps[0] == "1";
                let model = ps[1].parse::<u8>().unwrap_or(0).min(3);
                let k1 = ps[2].parse::<u8>().unwrap_or(0);
                let k2 = ps[3].parse::<u8>().unwrap_or(0);
                if k1 != 0 && k2 != 0 && k1 != k2 && pairs.len() < 20 {
                    pairs.push(SocdPair {
                        enabled: en,
                        model,
                        key1_hid: k1,
                        key2_hid: k2,
                    });
                }
            }
        }
    }
    match hid::set_socd_pairs(&pairs) {
        Ok(()) => ok_json(),
        Err(e) => err_json(&e),
    }
}

fn api_save_auto(body: &str, state: &Arc<Mutex<AppState>>, hwnd_holder: &Arc<Mutex<usize>>) -> String {
    let f = parse_form(body);
    let mut st = state.lock().unwrap();
    if let Some(v) = f.get("otomatik") {
        st.cfg.otomatik = v == "1" || v == "true";
    }
    if let Some(v) = f.get("mod") {
        st.cfg.mod_turu = if v == "on_planda" {
            SwitchMode::OnPlanda
        } else {
            SwitchMode::OyunAcikken
        };
    }
    if let Some(v) = f.get("masaustuProfil") {
        if let Ok(p) = v.parse::<u8>() {
            if (1..=4).contains(&p) {
                st.cfg.masaustu_profil = p;
            }
        }
    }
    if let Some(raw) = f.get("oyunlar") {
        let mut rules = Vec::new();
        for entry in raw.split('\n') {
            if let Some((exe, rhs)) = entry.split_once('=') {
                let e = exe.trim().to_ascii_lowercase();
                let mut parts = rhs.split(':');
                let prof_s = parts.next().unwrap_or("").trim();
                let mode_s = parts.next().unwrap_or("genel").trim();
                if let Ok(p) = prof_s.parse::<u8>() {
                    if !e.is_empty() && (1..=4).contains(&p) {
                        rules.push(GameRule {
                            exe_name: e,
                            profile: p,
                            mode: RuleMode::parse(mode_s),
                        });
                    }
                }
            }
        }
        st.cfg.oyunlar = rules;
    }
    st.manual_override = false;
    st.last_auto_target = None;
    let _ = st.cfg.save(&config_path());
    drop(st);

    if let Some(v) = f.get("startup") {
        let want = v == "1" || v == "true";
        let open_win = state.lock().unwrap().cfg.baslangic_pencere;
        tray::set_startup_mode(want, open_win);
    }

    notify_tray(hwnd_holder);
    ok_json()
}

fn api_get_system(state: &Arc<Mutex<AppState>>) -> String {
    let st = state.lock().unwrap();
    let startup_cmd = tray::startup_command();
    let startup_on = startup_cmd.is_some();
    let exe_path = std::env::current_exe()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default();
    let cfg_p = config_path().to_string_lossy().to_string();
    format!(
        r#"{{"ok":true,"startup":{},"startupWindow":{},"startupProfile":{},"auroraAutoStart":{},"autoUpdate":{},"version":"{}","startupCmd":"{}","exePath":"{}","configPath":"{}"}}"#,
        startup_on,
        st.cfg.baslangic_pencere,
        st.cfg.baslangic_profil,
        st.cfg.aurora.enabled,
        st.cfg.oto_guncelle,
        updater::CURRENT_VERSION,
        json_esc(startup_cmd.as_deref().unwrap_or("")),
        json_esc(&exe_path),
        json_esc(&cfg_p),
    )
}

fn api_set_system(body: &str, state: &Arc<Mutex<AppState>>, hwnd_holder: &Arc<Mutex<usize>>) -> String {
    let f = parse_form(body);
    if let Some(act) = f.get("action") {
        return match act.as_str() {
            "desktop_shortcut" => match tray::create_shortcut(false) {
                Ok(p) => format!(r#"{{"ok":true,"path":"{}"}}"#, json_esc(&p)),
                Err(e) => err_json(&e),
            },
            "startmenu_shortcut" => match tray::create_shortcut(true) {
                Ok(p) => format!(r#"{{"ok":true,"path":"{}"}}"#, json_esc(&p)),
                Err(e) => err_json(&e),
            },
            "open_folder" => {
                tray::open_app_folder();
                ok_json()
            }
            _ => err_json("Bilinmeyen eylem"),
        };
    }

    let open_win;
    let mut want_startup = tray::is_startup_enabled();
    let mut startup_changed = false;
    {
        let mut st = state.lock().unwrap();
        if let Some(v) = f.get("startupWindow") {
            st.cfg.baslangic_pencere = v == "1" || v == "true";
            startup_changed = true;
        }
        if let Some(v) = f.get("startupProfile").and_then(|s| s.parse::<u8>().ok()) {
            if v <= 4 {
                st.cfg.baslangic_profil = v;
            }
        }
        if let Some(v) = f.get("auroraAutoStart") {
            st.cfg.aurora.enabled = v == "1" || v == "true";
        }
        if let Some(v) = f.get("autoUpdate") {
            st.cfg.oto_guncelle = v == "1" || v == "true";
        }
        if let Some(v) = f.get("startup") {
            want_startup = v == "1" || v == "true";
            startup_changed = true;
        }
        open_win = st.cfg.baslangic_pencere;
        let _ = st.cfg.save(&config_path());
    }
    if startup_changed {
        tray::set_startup_mode(want_startup, open_win);
    }
    notify_tray(hwnd_holder);
    api_get_system(state)
}

fn api_install_update(hwnd_holder: &Arc<Mutex<usize>>) -> String {
    match updater::install_update(true) {
        Ok(ver) => {
            let hh = Arc::clone(hwnd_holder);
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(350));
                if let Ok(g) = hh.lock() {
                    let hwnd = *g;
                    if hwnd != 0 {
                        unsafe {
                            tray::PostMessageW(hwnd as *mut c_void, WM_APP_EXIT_APP, 0, 0);
                        }
                    }
                }
            });
            format!(r#"{{"ok":true,"version":"{}"}}"#, json_esc(&ver))
        }
        Err(e) => err_json(&e),
    }
}

fn parse_hex_rgb(s: &str, def: [u8; 3]) -> [u8; 3] {
    let h = s.trim().trim_start_matches('#');
    if h.len() == 6 {
        let r = u8::from_str_radix(&h[0..2], 16).unwrap_or(def[0]);
        let g = u8::from_str_radix(&h[2..4], 16).unwrap_or(def[1]);
        let b = u8::from_str_radix(&h[4..6], 16).unwrap_or(def[2]);
        [r, g, b]
    } else {
        def
    }
}

fn api_set_aurora(body: &str, state: &Arc<Mutex<AppState>>, hwnd_holder: &Arc<Mutex<usize>>) -> String {
    let f = parse_form(body);
    let mut c = aurora::get_config();
    if let Some(v) = f.get("enabled") {
        c.enabled = v == "1" || v == "true";
    }
    if let Some(v) = f.get("baseMode") {
        c.base_mode = v.trim().to_ascii_lowercase();
    }
    if let Some(v) = f.get("fps").and_then(|s| s.parse::<u8>().ok()) {
        c.fps = v.clamp(10, 40);
    }
    if let Some(v) = f.get("brightness").and_then(|s| s.parse::<u8>().ok()) {
        c.brightness = v.clamp(10, 100);
    }
    if let Some(v) = f.get("speed").and_then(|s| s.parse::<u8>().ok()) {
        c.speed = v.clamp(10, 250);
    }
    if let Some(v) = f.get("color1") {
        c.color1 = parse_hex_rgb(v, c.color1);
    }
    if let Some(v) = f.get("color2") {
        c.color2 = parse_hex_rgb(v, c.color2);
    }
    if let Some(v) = f.get("audioPalette") {
        c.audio_palette = v.trim().to_ascii_lowercase();
    }
    if let Some(v) = f.get("audioGain").and_then(|s| s.parse::<u16>().ok()) {
        c.audio_gain = v.clamp(25, 350);
    }
    if let Some(v) = f.get("ambilightSat").and_then(|s| s.parse::<u16>().ok()) {
        c.ambilight_sat = v.clamp(100, 260);
    }
    if let Some(v) = f.get("sysBar") {
        c.sys_bar = v.trim().to_ascii_lowercase();
    }
    if let Some(v) = f.get("gamingPreset") {
        c.gaming_preset = v.trim().to_ascii_lowercase();
    }
    if let Some(v) = f.get("gamingColor") {
        c.gaming_color = parse_hex_rgb(v, c.gaming_color);
    }
    if let Some(v) = f.get("shortcutOverlay") {
        c.shortcut_overlay = v == "1" || v == "true";
    }
    if let Some(v) = f.get("capsColor") {
        c.caps_color = parse_hex_rgb(v, c.caps_color);
    }
    if let Some(v) = f.get("reactiveOverlay") {
        c.reactive_overlay = v == "1" || v == "true";
    }
    if let Some(v) = f.get("reactiveColor") {
        c.reactive_color = parse_hex_rgb(v, c.reactive_color);
    }

    match aurora::set_config(c.clone()) {
        Ok(()) => {
            if let Ok(mut st) = state.lock() {
                st.cfg.aurora = c;
                let _ = st.cfg.save(&config_path());
            }
            notify_tray(hwnd_holder);
            aurora::status_to_json()
        }
        Err(e) => err_json(&e),
    }
}
