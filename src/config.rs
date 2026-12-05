// Ayar dosyası (ayarlar.ini) okuma/yazma modülü
// Programla aynı klasörde durur; kullanıcı Not Defteri ile kolayca yeni oyun ekleyebilir.

use std::fs;
use std::path::{Path, PathBuf};

use crate::aurora::AuroraConfig;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwitchMode {
    /// Listeden bir oyun açık olduğu sürece oyun profilinde kalır, tamamen kapanınca masaüstü profiline döner.
    OyunAcikken,
    /// Sadece oyun penceresi ön plandayken oyun profiline geçer; Alt+Tab yapınca masaüstü profiline döner.
    OnPlanda,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleMode {
    /// Genel ayardaki moda (Oyun Açıkken / Ön Planda) uyar
    Genel,
    /// Sadece bu programın penceresi aktif (ön planda) iken profile geçer (Chrome, Discord, Spotify, VS Code vb.)
    OnPlanda,
    /// Bu program arka planda bile açık olduğu sürece profile geçer (oyunlar için)
    Acikken,
}

impl RuleMode {
    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "on_planda" | "onplanda" | "pencere" | "odak" => Self::OnPlanda,
            "acikken" | "oyun_acikken" | "calisirken" => Self::Acikken,
            _ => Self::Genel,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Genel => "genel",
            Self::OnPlanda => "on_planda",
            Self::Acikken => "acikken",
        }
    }
}

#[derive(Debug, Clone)]
pub struct GameRule {
    pub exe_name: String, // küçük harfle saklanır, ör. "valorant-win64-shipping.exe" veya "chrome.exe"
    pub profile: u8,      // 1..=4
    pub mode: RuleMode,
}

#[derive(Debug, Clone)]
pub struct Config {
    pub otomatik: bool,
    pub mod_turu: SwitchMode,
    pub masaustu_profil: u8,
    pub kontrol_ms: u64,
    pub baslangic_pencere: bool, // false = sessizce tepside (--tepsi), true = pencere acik
    pub baslangic_profil: u8,    // 0 = degistirme, 1..=4 = acilista bu profile gec
    pub oto_guncelle: bool,      // true = yeni GitHub surumu cikinca masaustundeyken otomatik indir & kur
    pub oyunlar: Vec<GameRule>,
    pub aurora: AuroraConfig,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            otomatik: true,
            mod_turu: SwitchMode::OyunAcikken,
            masaustu_profil: 1,
            kontrol_ms: 750,
            baslangic_pencere: false,
            baslangic_profil: 0,
            oto_guncelle: true,
            oyunlar: vec![
                GameRule { exe_name: "valorant-win64-shipping.exe".into(), profile: 2, mode: RuleMode::Genel },
                GameRule { exe_name: "project8.exe".into(), profile: 2, mode: RuleMode::Genel }, // Deadlock
                GameRule { exe_name: "deadlock.exe".into(), profile: 2, mode: RuleMode::Genel },
                GameRule { exe_name: "rainbowsix.exe".into(), profile: 2, mode: RuleMode::Genel },
                GameRule { exe_name: "rainbowsix_vulkan.exe".into(), profile: 2, mode: RuleMode::Genel },
                GameRule { exe_name: "rainbowsix_dx11.exe".into(), profile: 2, mode: RuleMode::Genel },
                GameRule { exe_name: "rainbowsix_be.exe".into(), profile: 2, mode: RuleMode::Genel },
                GameRule { exe_name: "r5apex.exe".into(), profile: 2, mode: RuleMode::Genel },
                GameRule { exe_name: "r5apex_dx12.exe".into(), profile: 2, mode: RuleMode::Genel },
                GameRule { exe_name: "cs2.exe".into(), profile: 2, mode: RuleMode::Genel },
            ],
            aurora: AuroraConfig::default(),
        }
    }
}

pub fn config_path() -> PathBuf {
    let mut exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("."));
    exe.pop();
    exe.push("ayarlar.ini");
    exe
}

impl Config {
    pub fn load_or_create(path: &Path) -> Self {
        if !path.exists() {
            let def = Self::default();
            let _ = def.save(path);
            return def;
        }
        match fs::read_to_string(path) {
            Ok(text) => Self::parse(&text),
            Err(_) => Self::default(),
        }
    }

    pub fn parse(text: &str) -> Self {
        let mut cfg = Self::default();
        let mut section = String::from("genel");
        let mut parsed_games: Vec<GameRule> = Vec::new();
        let mut saw_oyunlar_section = false;

        let parse_rgb = |s: &str, def: [u8; 3]| -> [u8; 3] {
            let h = s.trim().trim_start_matches('#');
            if h.len() == 6 {
                let r = u8::from_str_radix(&h[0..2], 16).unwrap_or(def[0]);
                let g = u8::from_str_radix(&h[2..4], 16).unwrap_or(def[1]);
                let b = u8::from_str_radix(&h[4..6], 16).unwrap_or(def[2]);
                [r, g, b]
            } else {
                def
            }
        };

        for raw_line in text.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
                continue;
            }
            if line.starts_with('[') && line.ends_with(']') {
                section = line[1..line.len() - 1].trim().to_ascii_lowercase();
                if section == "oyunlar" {
                    saw_oyunlar_section = true;
                }
                continue;
            }
            let Some((k_raw, v_raw)) = line.split_once('=') else {
                continue;
            };
            let k = k_raw.trim();
            // Satir ici ; yorumunu temizle (# hex renk kodu olabilir, [aurora] disinda kes)
            let v = if section == "aurora" {
                v_raw.split(';').next().unwrap_or("").trim()
            } else {
                v_raw.split(&['#', ';'][..]).next().unwrap_or("").trim()
            };

            if section == "oyunlar" || section == "programlar" {
                let mut parts = v.split(',');
                let prof_s = parts.next().unwrap_or("").trim();
                let mode_s = parts.next().unwrap_or("genel").trim();
                if let Ok(p) = prof_s.parse::<u8>() {
                    if (1..=4).contains(&p) && !k.is_empty() {
                        parsed_games.push(GameRule {
                            exe_name: k.to_ascii_lowercase(),
                            profile: p,
                            mode: RuleMode::parse(mode_s),
                        });
                    }
                }
            } else if section == "aurora" {
                let b_val = matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "evet" | "acik");
                match k.to_ascii_lowercase().as_str() {
                    "acik" => cfg.aurora.enabled = b_val,
                    "efekt" => cfg.aurora.base_mode = v.to_ascii_lowercase(),
                    "fps" => if let Ok(n) = v.parse::<u8>() { cfg.aurora.fps = n.clamp(10, 40); },
                    "parlaklik" => if let Ok(n) = v.parse::<u8>() { cfg.aurora.brightness = n.clamp(10, 100); },
                    "hiz" => if let Ok(n) = v.parse::<u8>() { cfg.aurora.speed = n.clamp(10, 250); },
                    "renk1" => cfg.aurora.color1 = parse_rgb(v, cfg.aurora.color1),
                    "renk2" => cfg.aurora.color2 = parse_rgb(v, cfg.aurora.color2),
                    "ses_palet" => cfg.aurora.audio_palette = v.to_ascii_lowercase(),
                    "ses_kazanc" => if let Ok(n) = v.parse::<u16>() { cfg.aurora.audio_gain = n.clamp(25, 350); },
                    "ambilight_doygunluk" => if let Ok(n) = v.parse::<u16>() { cfg.aurora.ambilight_sat = n.clamp(100, 260); },
                    "sistem_bar" => cfg.aurora.sys_bar = v.to_ascii_lowercase(),
                    "oyun_vurgu" => cfg.aurora.gaming_preset = v.to_ascii_lowercase(),
                    "oyun_renk" => cfg.aurora.gaming_color = parse_rgb(v, cfg.aurora.gaming_color),
                    "kisayol_katman" => cfg.aurora.shortcut_overlay = b_val,
                    "caps_renk" => cfg.aurora.caps_color = parse_rgb(v, cfg.aurora.caps_color),
                    "reaktif_katman" => cfg.aurora.reactive_overlay = b_val,
                    "reaktif_renk" => cfg.aurora.reactive_color = parse_rgb(v, cfg.aurora.reactive_color),
                    _ => {}
                }
            } else {
                match k.to_ascii_lowercase().as_str() {
                    "otomatik" => {
                        cfg.otomatik = matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "evet" | "acik");
                    }
                    "mod" => {
                        cfg.mod_turu = match v.to_ascii_lowercase().as_str() {
                            "on_planda" | "onplanda" | "alttab" => SwitchMode::OnPlanda,
                            _ => SwitchMode::OyunAcikken,
                        };
                    }
                    "masaustu_profil" => {
                        if let Ok(p) = v.parse::<u8>() {
                            if (1..=4).contains(&p) {
                                cfg.masaustu_profil = p;
                            }
                        }
                    }
                    "kontrol_ms" => {
                        if let Ok(ms) = v.parse::<u64>() {
                            cfg.kontrol_ms = ms.clamp(250, 5000);
                        }
                    }
                    "baslangic_pencere" => {
                        cfg.baslangic_pencere = matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "evet" | "acik");
                    }
                    "baslangic_profil" => {
                        if let Ok(p) = v.parse::<u8>() {
                            if p <= 4 {
                                cfg.baslangic_profil = p;
                            }
                        }
                    }
                    "oto_guncelle" => {
                        cfg.oto_guncelle = matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "evet" | "acik");
                    }
                    _ => {}
                }
            }
        }

        if saw_oyunlar_section {
            cfg.oyunlar = parsed_games;
        }
        cfg
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let mod_str = match self.mod_turu {
            SwitchMode::OyunAcikken => "oyun_acikken",
            SwitchMode::OnPlanda => "on_planda",
        };
        let hex = |c: [u8; 3]| format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2]);
        let a = &self.aurora;
        let mut out = String::new();
        out.push_str("# Wraith W100 Otomatik Profil Ayarlari\n");
        out.push_str("# Degisiklik yaptiktan sonra tepsiden 'Ayarlari Yeniden Yukle' diyebilirsin.\n\n");
        out.push_str("[genel]\n");
        out.push_str(&format!("otomatik = {}\n", if self.otomatik { "evet" } else { "hayir" }));
        out.push_str("# mod secenekleri:\n");
        out.push_str("#   oyun_acikken : Oyun acik oldugu surece oyun profilinde kalir, kapaninca doner\n");
        out.push_str("#   on_planda    : Sadece oyun on plandayken oyun profili, Alt+Tab yapinca masaustu profili\n");
        out.push_str(&format!("mod = {}\n", mod_str));
        out.push_str(&format!("masaustu_profil = {}\n", self.masaustu_profil));
        out.push_str(&format!("kontrol_ms = {}\n", self.kontrol_ms));
        out.push_str(&format!("baslangic_pencere = {}\n", if self.baslangic_pencere { "evet" } else { "hayir" }));
        out.push_str(&format!("baslangic_profil = {}\n", self.baslangic_profil));
        out.push_str(&format!("oto_guncelle = {}\n\n", if self.oto_guncelle { "evet" } else { "hayir" }));
        out.push_str("[oyunlar]\n");
        out.push_str("# Format: program_veya_oyun.exe = profil_numarasi[, on_planda|acikken|genel]\n");
        out.push_str("# Ornek: chrome.exe = 3, on_planda   |   cs2.exe = 3, acikken\n");
        for g in &self.oyunlar {
            if g.mode == RuleMode::Genel {
                out.push_str(&format!("{} = {}\n", g.exe_name, g.profile));
            } else {
                out.push_str(&format!("{} = {}, {}\n", g.exe_name, g.profile, g.mode.as_str()));
            }
        }
        out.push_str("# League of Legends.exe = 2\n\n");
        out.push_str("[aurora]\n");
        out.push_str(&format!("acik = {}\n", if a.enabled { "evet" } else { "hayir" }));
        out.push_str(&format!("efekt = {}\n", a.base_mode));
        out.push_str(&format!("fps = {}\n", a.fps));
        out.push_str(&format!("parlaklik = {}\n", a.brightness));
        out.push_str(&format!("hiz = {}\n", a.speed));
        out.push_str(&format!("renk1 = {}\n", hex(a.color1)));
        out.push_str(&format!("renk2 = {}\n", hex(a.color2)));
        out.push_str(&format!("ses_palet = {}\n", a.audio_palette));
        out.push_str(&format!("ses_kazanc = {}\n", a.audio_gain));
        out.push_str(&format!("ambilight_doygunluk = {}\n", a.ambilight_sat));
        out.push_str(&format!("sistem_bar = {}\n", a.sys_bar));
        out.push_str(&format!("oyun_vurgu = {}\n", a.gaming_preset));
        out.push_str(&format!("oyun_renk = {}\n", hex(a.gaming_color)));
        out.push_str(&format!("kisayol_katman = {}\n", if a.shortcut_overlay { "evet" } else { "hayir" }));
        out.push_str(&format!("caps_renk = {}\n", hex(a.caps_color)));
        out.push_str(&format!("reaktif_katman = {}\n", if a.reactive_overlay { "evet" } else { "hayir" }));
        out.push_str(&format!("reaktif_renk = {}\n", hex(a.reactive_color)));
        fs::write(path, out)
    }
}
