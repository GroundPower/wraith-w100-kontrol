# Yeni surum yayinlama scripti:
# Kullanim: .\yayinla.ps1 "Degisiklik notlari"
param(
    [string]$Notlar = "Guncelleme ve iyilestirmeler"
)

$ErrorActionPreference = "Stop"
$Repo = "GroundPower/wraith-w100-kontrol"
Set-Location $PSScriptRoot

# 1) Cargo.toml'dan surumu oku
$cargoText = Get-Content "Cargo.toml" -Raw
if ($cargoText -notmatch 'version\s*=\s*"([^"]+)"') {
    throw "Cargo.toml icinde version bulunamadi"
}
$Ver = $Matches[1]
$Tag = "v$Ver"
Write-Host "Yayinlanacak surum: $Tag" -ForegroundColor Cyan

# 2) Release derle (D:\Rust varsa orayi kullan)
if (Test-Path "D:\Rust\cargo\bin\cargo.exe") {
    $env:RUSTUP_HOME = "D:\Rust\rustup"
    $env:CARGO_HOME = "D:\Rust\cargo"
    $env:CARGO_TARGET_DIR = "D:\Rust\target"
    $env:PATH = "D:\Rust\cargo\bin;$env:PATH"
    $exePath = "D:\Rust\target\release\wraith-profil.exe"
} else {
    $exePath = Join-Path $PSScriptRoot "target\release\wraith-profil.exe"
}

cargo build --release
if ($LASTEXITCODE -ne 0) { throw "Derleme basarisiz" }

$sha = (Get-FileHash $exePath -Algorithm SHA256).Hash.ToLower()
$today = (Get-Date).ToString("yyyy-MM-dd")
$dlUrl = "https://github.com/$Repo/releases/download/$Tag/wraith-profil.exe"

# 3) surum.json guncelle
$manifest = [ordered]@{
    surum       = $Ver
    etiket      = $Tag
    tarih       = $today
    sha256      = $sha
    indirme_url = $dlUrl
    notlar      = $Notlar
}
$manifest | ConvertTo-Json -Depth 3 | Set-Content -Path "surum.json" -Encoding UTF8

# 4) Yerel kopyalari guncelle (D:\WraithW100 varsa)
if (Test-Path "D:\WraithW100") {
    Get-Process wraith-profil -ErrorAction SilentlyContinue | Stop-Process -Force
    Start-Sleep -Milliseconds 300
    Copy-Item $exePath "D:\WraithW100\wraith-profil.exe" -Force
}

# 5) Git commit + tag + push
git add -A
git commit -m "Surum $Tag - $Notlar" 2>$null
git tag -f $Tag
git push -u origin main
git push -f origin $Tag

# 6) Git Credential Manager'dan token alip GitHub Release olustur + .exe yukle
$credInput = "protocol=https`nhost=github.com`n`n"
$credOut = $credInput | git credential fill
$token = ($credOut | Where-Object { $_ -like "password=*" } | Select-Object -First 1) -replace "^password=", ""
if (-not $token) { throw "GitHub kimlik bilgisi alinamadi" }

$headers = @{
    Authorization = "Bearer $token"
    Accept        = "application/vnd.github+json"
    "User-Agent"  = "WraithW100Publisher"
}

$relBody = @{
    tag_name = $Tag
    name     = "Wraith W100 Kontrol Merkezi $Tag"
    body     = "$Notlar`n`nSHA256: $sha"
    draft    = $false
    prerelease = $false
} | ConvertTo-Json -Depth 3

$rel = Invoke-RestMethod -Uri "https://api.github.com/repos/$Repo/releases" -Method Post -Headers $headers -Body ([System.Text.Encoding]::UTF8.GetBytes($relBody)) -ContentType "application/json; charset=utf-8"
$uploadUrl = ($rel.upload_url -replace "\{\?name,label\}$", "") + "?name=wraith-profil.exe"

$upHeaders = @{
    Authorization = "Bearer $token"
    "User-Agent"  = "WraithW100Publisher"
}
Invoke-RestMethod -Uri $uploadUrl -Method Post -Headers $upHeaders -InFile $exePath -ContentType "application/octet-stream" | Out-Null

Write-Host "TAMAM! $Tag yayinlandi: $($rel.html_url)" -ForegroundColor Green
