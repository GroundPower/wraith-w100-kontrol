// GitHub Releases + surum.json tabanli otomatik guncelleme motoru (Saf Rust, sifir crate)
// - GitHub: https://github.com/GroundPower/wraith-w100-kontrol
// - Once GitHub Releases API (/releases/latest), rate-limit olursa raw surum.json yedegine bakar.
// - Indirilen .exe dosyasinin MZ basligini, boyutunu ve (varsa) SHA-256 ozetini dogrular.
// - Eski .exe'yi silmez, wraith-profil.old.exe olarak yedekler; ayarlar.ini'ye hic dokunmaz.

use std::fs;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Mutex, OnceLock};

use crate::aurora;
use crate::hid;

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const GITHUB_REPO: &str = "GroundPower/wraith-w100-kontrol";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone)]
pub struct UpdateInfo {
    pub checked: bool,
    pub checking: bool,
    pub available: bool,
    pub current_version: String,
    pub latest_version: String,
    pub notes: String,
    pub download_url: String,
    pub sha256: String,
    pub release_url: String,
    pub last_err: String,
    pub installing: bool,
}

impl Default for UpdateInfo {
    fn default() -> Self {
        Self {
            checked: false,
            checking: false,
            available: false,
            current_version: CURRENT_VERSION.to_string(),
            latest_version: CURRENT_VERSION.to_string(),
            notes: String::new(),
            download_url: String::new(),
            sha256: String::new(),
            release_url: format!("https://github.com/{}/releases", GITHUB_REPO),
            last_err: String::new(),
            installing: false,
        }
    }
}

static UPDATE_STATE: OnceLock<Mutex<UpdateInfo>> = OnceLock::new();
fn state_lock() -> &'static Mutex<UpdateInfo> {
    UPDATE_STATE.get_or_init(|| Mutex::new(UpdateInfo::default()))
}

pub fn get_info() -> UpdateInfo {
    state_lock().lock().unwrap().clone()
}

/// "v1.2.3" -> (1, 2, 3)
fn parse_semver(v: &str) -> (u32, u32, u32) {
    let clean = v.trim().trim_start_matches(['v', 'V']);
    let mut it = clean.split('.');
    let a = it.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let b = it.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let c = it
        .next()
        .and_then(|s| s.split('-').next())
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    (a, b, c)
}

pub fn is_newer(remote: &str, current: &str) -> bool {
    parse_semver(remote) > parse_semver(current)
}

fn curl_get(url: &str, timeout_s: u32) -> Result<String, String> {
    let out = Command::new("curl.exe")
        .args([
            "-sSL",
            "--fail",
            "--max-time",
            &timeout_s.to_string(),
            "-H",
            &format!("User-Agent: WraithW100Kontrol/{}", CURRENT_VERSION),
            "-H",
            "Accept: application/vnd.github+json",
            url,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("curl çalıştırılamadı: {}", e))?;
    if !out.status.success() {
        return Err(format!(
            "HTTP isteği başarısız (kod {:?})",
            out.status.code()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

fn curl_download(url: &str, dest: &PathBuf) -> Result<(), String> {
    let out = Command::new("curl.exe")
        .args([
            "-sSL",
            "--fail",
            "--max-time",
            "60",
            "-H",
            &format!("User-Agent: WraithW100Kontrol/{}", CURRENT_VERSION),
            "-o",
            &dest.to_string_lossy(),
            url,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("İndirme başlatılamadı: {}", e))?;
    if !out.status.success() {
        return Err("Yeni sürüm dosyası indirilemedi".into());
    }
    Ok(())
}

/// JSON icinden basit string alan cekici ("key": "value" veya "key":"value")
fn extract_json_str(json: &str, key: &str) -> Option<String> {
    let pat = format!("\"{}\"", key);
    let mut search_from = 0;
    while let Some(pos) = json[search_from..].find(&pat) {
        let mut i = search_from + pos + pat.len();
        let bytes = json.as_bytes();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i < bytes.len() && bytes[i] == b':' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < bytes.len() && bytes[i] == b'"' {
                i += 1;
                let mut out = String::new();
                while i < bytes.len() {
                    let c = bytes[i];
                    if c == b'\\' && i + 1 < bytes.len() {
                        i += 1;
                        match bytes[i] {
                            b'n' => out.push('\n'),
                            b'r' => {}
                            b't' => out.push('\t'),
                            b'"' => out.push('"'),
                            b'\\' => out.push('\\'),
                            b'/' => out.push('/'),
                            other => out.push(other as char),
                        }
                        i += 1;
                        continue;
                    }
                    if c == b'"' {
                        return Some(out);
                    }
                    // UTF-8 karakterlerini koru
                    let ch = json[i..].chars().next()?;
                    out.push(ch);
                    i += ch.len_utf8();
                }
            }
        }
        search_from += pos + pat.len();
    }
    None
}

/// Releases JSON icinden wraith-profil.exe indirme linkini bulur.
fn extract_exe_download_url(json: &str) -> Option<String> {
    let mut from = 0;
    let pat = "\"browser_download_url\"";
    while let Some(pos) = json[from..].find(pat) {
        let slice = &json[from + pos..];
        if let Some(url) = extract_json_str(slice, "browser_download_url") {
            if url.to_ascii_lowercase().ends_with(".exe") {
                return Some(url);
            }
        }
        from += pos + pat.len();
    }
    None
}

/// Release notlarindan "SHA256: <64 hex>" satirini ayiklar.
fn extract_sha256_from_notes(notes: &str) -> String {
    for line in notes.lines() {
        let up = line.to_ascii_uppercase();
        if let Some(idx) = up.find("SHA256") {
            let rest = &line[idx + 6..];
            for tok in rest.split(|c: char| !c.is_ascii_hexdigit()) {
                if tok.len() == 64 {
                    return tok.to_ascii_lowercase();
                }
            }
        }
    }
    String::new()
}

/// GitHub uzerinden en son surumu kontrol eder (senkron; arka plan veya API thread'inden cagirilir).
pub fn check_now() -> UpdateInfo {
    {
        let mut st = state_lock().lock().unwrap();
        st.checking = true;
        st.last_err.clear();
    }

    let api_url = format!("https://api.github.com/repos/{}/releases/latest", GITHUB_REPO);
    let raw_url = format!("https://raw.githubusercontent.com/{}/main/surum.json", GITHUB_REPO);

    let mut result: Result<(String, String, String, String, String), String> = Err("Kontrol edilemedi".into());

    // 1) Once GitHub Releases API'ye bak
    if let Ok(json) = curl_get(&api_url, 10) {
        if let Some(tag) = extract_json_str(&json, "tag_name") {
            let ver = tag.trim().trim_start_matches(['v', 'V']).to_string();
            let notes = extract_json_str(&json, "body").unwrap_or_default();
            let rel_url = extract_json_str(&json, "html_url")
                .unwrap_or_else(|| format!("https://github.com/{}/releases/tag/{}", GITHUB_REPO, tag));
            let dl_url = extract_exe_download_url(&json).unwrap_or_else(|| {
                format!(
                    "https://github.com/{}/releases/download/{}/wraith-profil.exe",
                    GITHUB_REPO, tag
                )
            });
            let sha = extract_sha256_from_notes(&notes);
            result = Ok((ver, notes, dl_url, sha, rel_url));
        }
    }

    // 2) Releases API rate-limit verdiyse veya ulasilamadiysa raw surum.json'a bak
    if result.is_err() {
        match curl_get(&raw_url, 10) {
            Ok(json) => {
                if let Some(ver_raw) = extract_json_str(&json, "surum") {
                    let ver = ver_raw.trim().trim_start_matches(['v', 'V']).to_string();
                    let tag = extract_json_str(&json, "etiket").unwrap_or_else(|| format!("v{}", ver));
                    let notes = extract_json_str(&json, "notlar").unwrap_or_default();
                    let sha = extract_json_str(&json, "sha256").unwrap_or_default().to_ascii_lowercase();
                    let dl_url = extract_json_str(&json, "indirme_url").unwrap_or_else(|| {
                        format!(
                            "https://github.com/{}/releases/download/{}/wraith-profil.exe",
                            GITHUB_REPO, tag
                        )
                    });
                    let rel_url = format!("https://github.com/{}/releases/tag/{}", GITHUB_REPO, tag);
                    result = Ok((ver, notes, dl_url, sha, rel_url));
                } else {
                    result = Err("surum.json okunamadı".into());
                }
            }
            Err(e) => {
                result = Err(format!("GitHub güncelleme kontrolü başarısız: {}", e));
            }
        }
    }

    let mut st = state_lock().lock().unwrap();
    st.checking = false;
    st.checked = true;
    match result {
        Ok((ver, notes, dl_url, sha, rel_url)) => {
            st.latest_version = ver.clone();
            st.available = is_newer(&ver, CURRENT_VERSION);
            st.notes = notes;
            st.download_url = dl_url;
            st.sha256 = sha;
            st.release_url = rel_url;
            st.last_err.clear();
        }
        Err(e) => {
            st.last_err = e;
        }
    }
    st.clone()
}

/// Indirip SHA-256 dogrular, eski .exe'yi yedekleyip yeni surume gecer ve kendini yeniden baslatir.
pub fn install_update(reopen_ui: bool) -> Result<String, String> {
    let mut info = get_info();
    if !info.checked || info.download_url.is_empty() {
        info = check_now();
    }
    if !info.available {
        return Err(format!("Zaten en güncel sürüm kurulu (v{})", CURRENT_VERSION));
    }

    let dl_url = info.download_url.clone();
    // Guvenlik: sadece kendi GitHub repomuzdan indirmeye izin ver
    let allowed = dl_url.starts_with(&format!("https://github.com/{}/", GITHUB_REPO))
        || dl_url.starts_with("https://objects.githubusercontent.com/");
    if !allowed {
        return Err("İndirme adresi doğrulanamadı".into());
    }

    {
        let mut st = state_lock().lock().unwrap();
        if st.installing {
            return Err("Güncelleme zaten sürüyor".into());
        }
        st.installing = true;
    }

    let exe_path = std::env::current_exe().map_err(|e| e.to_string())?;
    let exe_dir = exe_path.parent().ok_or("Program klasörü bulunamadı")?;
    let new_path = exe_dir.join("wraith-profil.new.exe");
    let old_path = exe_dir.join("wraith-profil.old.exe");

    let dl_res = curl_download(&dl_url, &new_path);
    if let Err(e) = dl_res {
        state_lock().lock().unwrap().installing = false;
        return Err(e);
    }

    let bytes = match fs::read(&new_path) {
        Ok(b) => b,
        Err(e) => {
            state_lock().lock().unwrap().installing = false;
            return Err(format!("İndirilen dosya okunamadı: {}", e));
        }
    };

    if bytes.len() < 100_000 || &bytes[0..2] != b"MZ" {
        let _ = fs::remove_file(&new_path);
        state_lock().lock().unwrap().installing = false;
        return Err("İndirilen dosya geçerli bir Windows .exe değil".into());
    }

    if info.sha256.len() == 64 {
        let got = sha256_hex(&bytes);
        if got != info.sha256.to_ascii_lowercase() {
            let _ = fs::remove_file(&new_path);
            state_lock().lock().unwrap().installing = false;
            return Err("SHA-256 doğrulaması başarısız (dosya bozuk veya eksik indi)".into());
        }
    }

    // Klavye canli efekt / travel test aciksa temizce kapat
    aurora::stop();
    hid::stop_travel_test();

    // Gizli PowerShell yardimcisi: bu PID kapaninca .exe'yi degistirip yeniden baslatir
    let pid = std::process::id();
    let esc = |p: &PathBuf| p.to_string_lossy().to_string().replace('\'', "''");
    let launch_args = if reopen_ui { "" } else { " -ArgumentList '--tepsi'" };
    let ps = format!(
        "for($i=0;$i -lt 50;$i++){{ if(-not (Get-Process -Id {pid} -ErrorAction SilentlyContinue)){{ break }}; Start-Sleep -Milliseconds 200 }}; \
         try {{ Copy-Item -LiteralPath '{cur}' -Destination '{old}' -Force -ErrorAction SilentlyContinue }} catch {{}}; \
         Move-Item -LiteralPath '{newp}' -Destination '{cur}' -Force; \
         Start-Process -FilePath '{cur}'{args}",
        pid = pid,
        cur = esc(&exe_path),
        old = esc(&old_path),
        newp = esc(&new_path),
        args = launch_args,
    );

    if let Err(e) = Command::new("powershell.exe")
        .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &ps])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
    {
        state_lock().lock().unwrap().installing = false;
        return Err(format!("Güncelleme yardımcısı başlatılamadı: {}", e));
    }

    Ok(info.latest_version)
}

// === Saf Rust SHA-256 (harici crate yok) ===

fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
        0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
        0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = Vec::with_capacity(((data.len() + 9 + 63) / 64) * 64);
    msg.extend_from_slice(data);
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut out = String::with_capacity(64);
    for v in h {
        out.push_str(&format!("{:08x}", v));
    }
    out
}

pub fn info_to_json(info: &UpdateInfo) -> String {
    let esc = |s: &str| {
        let mut o = String::with_capacity(s.len() + 4);
        for ch in s.chars() {
            match ch {
                '\\' => o.push_str("\\\\"),
                '"' => o.push_str("\\\""),
                '\n' => o.push_str("\\n"),
                '\r' => {}
                '\t' => o.push_str("\\t"),
                c => o.push(c),
            }
        }
        o
    };
    format!(
        r#"{{"ok":true,"checked":{},"checking":{},"available":{},"installing":{},"currentVersion":"{}","latestVersion":"{}","notes":"{}","releaseUrl":"{}","repo":"{}","lastErr":"{}"}}"#,
        info.checked,
        info.checking,
        info.available,
        info.installing,
        esc(&info.current_version),
        esc(&info.latest_version),
        esc(&info.notes),
        esc(&info.release_url),
        GITHUB_REPO,
        esc(&info.last_err),
    )
}
