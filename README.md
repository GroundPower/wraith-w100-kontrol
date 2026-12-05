# Wraith W100 Kontrol Merkezi (Saf Rust)

**Wraith W100** (`VID 0x2E3C`, `PID 0xC368`) manyetik switch klavye için sıfır harici bağımlılıkla (**0 crate**, ~640 KB tek `.exe`) yazılmış çevrimdışı Windows masaüstü kontrol merkezi.

## Özellikler

- **⚡ Tetikleme & Rapid Trigger:** 108 tuşluk interaktif harita, `0.01 mm` hassasiyetle basma/bırakma (RT) ayarı, hazır oyun/yazım presetleri ve canlı **Travel Test** ölçer.
- **🎯 Ölü Bölge, Polling Rate & Kalibrasyon:** Üst/alt ölü bölge, `1000 / 2000 / 4000 / 8000 Hz` polling rate ve manyetik sensör kalibrasyonu.
- **⚔️ SOCD / Snap Tap:** Donanım içi SOCD aç/kapa, `A+D` vb. tuş çifti ekleme (Son Basılan / Öncelikli / Nötr).
- **🌈 Genişletilmiş RGB Stüdyosu:** 15 dahili efekt, 6 yön, 24 hazır renk, R/G/B + HEX, 108 tuşluk fırça/silgi/damlalık boyama, 2 renkli geçiş (gradient), 8 hazır tema ve 2 donanım slotu.
- **✨ Aurora Canlı RGB Motoru (Katmanlı):** `0x17` / `0x0F` ile doğrudan klavyenin RAM'ine 30 FPS canlı akış (flash bellek aşındırmaz):
  - **WASAPI Ses Ekolayzırı** (22 logaritmik bant) & **Bass Nabız**
  - **Ekran Ambilight** (`22×6` canlı masaüstü renk yakalama)
  - **Kuzey Işıkları (Plazma)**, **Gökkuşağı**, **Matrix Yağmuru**, **Ateş**, **Nefes**
  - Üst katmanlar: **F1–F12 Canlı CPU/RAM Barı**, **WASD/FPS/MOBA Sabit Vurgu**, **Ctrl/Alt/Win Kısayol & Caps Lock**, **Basılan Tuş Dalga Efekti** (hook kullanmaz, anti-cheat güvenlidir).
- **🎮 Program & Oyun Bazlı Otomatik Profil:** Hem oyunlar (`Açıkken`) hem de Chrome, Discord, Spotify, VS Code gibi masaüstü uygulamaları (`Ön Planda`) için otomatik profil geçişi.
- **⚙️ Windows Başlangıç & GitHub Otomatik Güncelleme:** Sessiz sistem tepsisi modu (`--tepsi`), kısayol oluşturucu ve GitHub Releases + `surum.json` üzerinden SHA-256 doğrulamalı otomatik güncelleme.

## Kurulum & Kullanım

1. [Releases](https://github.com/GroundPower/wraith-w100-kontrol/releases/latest) sayfasından `wraith-profil.exe` dosyasını indirip kalıcı bir klasöre (ör. `D:\WraithW100\`) koyun.
2. Çift tıklayarak açın. Pencereyi kapattığınızda sistem tepsisinde sessizce çalışmaya devam eder.
3. Terminal parametreleri:
   - `wraith-profil.exe --tepsi` — Pencere açmadan sessizce tepside başlar
   - `wraith-profil.exe --durum` — Aktif donanım profilini yazdırır
   - `wraith-profil.exe --profil <1..4>` — Profili değiştirir
   - `wraith-profil.exe --snapshot` — Klavye ayar özetini okur

## Kaynaktan Derleme

```powershell
cargo build --release
```

Harici crate gerekmez (`Cargo.toml` bağımlılık listesi boştur), standart Windows `x86_64-pc-windows-gnu` veya `msvc` araç zinciriyle doğrudan derlenir.
