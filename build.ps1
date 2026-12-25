param([switch]$Msi)
$ErrorActionPreference = 'Stop'
$version = '2026.12.2'
$sha256 = '6957105ACAF646BD45A85F651057BDE93738A7124DC41D6324F8ABFE530A7264'
$url = "https://github.com/cloudflare/cloudflared/releases/download/$version/cloudflared-windows-amd64.exe"
$wixSha256 = 'E1864FCA96756322EAA1D8AC64BB9EC2CA83ADCD25B2DA08126CAB8AD9C681F2'
$wixUrl = 'https://api.nuget.org/v3-flatcontainer/wixsharp.wix.bin/3.14.1/wixsharp.wix.bin.3.14.1.nupkg'

function Assert-Ok($what) { if ($LASTEXITCODE) { throw "Falhou: $what" } }

Push-Location $PSScriptRoot
$saved = $env:RUSTFLAGS, $env:CARGO_TARGET_DIR
try {
    $env:CARGO_TARGET_DIR = Join-Path $PSScriptRoot 'target'
    $helper = 'assets\cloudflared.exe'
    if (-not (Test-Path $helper)) { Invoke-WebRequest $url -OutFile $helper }
    if ((Get-FileHash $helper).Hash -ne $sha256) {
        throw 'O cloudflared.exe não é o esperado. Confira a origem antes de trocar o hash.'
    }

    $env:RUSTFLAGS = "--remap-path-prefix=$env:USERPROFILE=local"
    cargo build --release --locked --manifest-path web\crypt\Cargo.toml --target wasm32-unknown-unknown
    Assert-Ok 'módulo do navegador'
    Copy-Item target\wasm32-unknown-unknown\release\skavurska_crypt.wasm web\skavurska.wasm

    $env:RUSTFLAGS += ' -C target-feature=+crt-static'
    cargo build --release --locked
    Assert-Ok 'aplicativo'
    $exe = (Resolve-Path 'target\release\skavurska.exe').Path

    $raw = [Text.Encoding]::Latin1.GetString([IO.File]::ReadAllBytes($exe))
    $raw = $raw.Replace('/C3Henri/Skavurska/releases/', '')
    foreach ($private in $env:USERNAME, $env:COMPUTERNAME) {
        foreach ($text in $private, ($private.ToCharArray() -join "`0")) {
            if ($raw.IndexOf($text, [StringComparison]::OrdinalIgnoreCase) -ge 0) {
                throw 'O executável contém o nome do usuário ou do PC.'
            }
        }
    }

    New-Item -ItemType Directory -Force dist | Out-Null
    Copy-Item $exe dist\Skavurska.exe
    if ($Msi) {
        $package = 'target\wix.zip'
        if (-not (Test-Path $package)) { Invoke-WebRequest $wixUrl -OutFile $package }
        if ((Get-FileHash $package).Hash -ne $wixSha256) { throw 'O pacote do WiX não é o esperado.' }
        Expand-Archive $package target\wix -Force
        $wix = 'target\wix\tools\bin'
        & "$wix\candle.exe" -nologo -arch x64 "-dSource=$exe" -out target\app.wixobj packaging\Skavurska.wxs
        Assert-Ok 'candle'
        & "$wix\light.exe" -nologo -sval -spdb -out dist\Skavurska-Setup.msi target\app.wixobj
        Assert-Ok 'light'
    }
    Get-FileHash dist\* | Format-Table Hash, @{ n = 'Arquivo'; e = { Split-Path $_.Path -Leaf } }
} finally {
    $env:RUSTFLAGS, $env:CARGO_TARGET_DIR = $saved
    Pop-Location
}
