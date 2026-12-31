<#
.SYNOPSIS
    Compila GraphitePDF en modo release (CRT estatico, sin dependencia de VCRUNTIME140.dll),
    genera los assets PNG para MSIX/Store a partir de app\resources\icons\logo.png,
    genera resources.pri con MakePri y empaqueta el archivo .msix listo para Microsoft Store.

.PARAMETER SkipCargoBuild
    Reutiliza target\release\GraphitePDF.exe existente sin volver a compilar.

.PARAMETER SignLocal
    Genera adicionalmente una copia firmada con un certificado autofirmado local
    (*_localtest.msix) para poder instalar y probar la app en esta PC o correr WACK.
    NOTA: Para subir a Microsoft Partner Center, subi siempre el .msix SIN firmar
    (GraphitePDF_<version>_x64.msix): Microsoft lo firma automaticamente.
#>
[CmdletBinding()]
param(
    [switch]$SkipCargoBuild,
    [switch]$SignLocal
)

$ErrorActionPreference = "Stop"

$RepoRoot   = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
$ManifestIn = Join-Path $PSScriptRoot "AppxManifest.xml"
$LogoSource = Join-Path $RepoRoot "app\resources\icons\logo.png"
$OutRoot    = Join-Path $RepoRoot "target\msix"
$StageDir   = Join-Path $OutRoot "staging"
$AssetsDir  = Join-Path $StageDir "Assets"
$StoreDir   = Join-Path $OutRoot "store-assets"

if (-not (Test-Path $ManifestIn)) { throw "No se encontro $ManifestIn" }
if (-not (Test-Path $LogoSource)) { throw "No se encontro $LogoSource" }

# Leer version y publisher desde AppxManifest.xml
[xml]$ManifestXml = Get-Content -Path $ManifestIn -Raw -Encoding UTF8
$Version   = $ManifestXml.Package.Identity.Version
$Arch      = $ManifestXml.Package.Identity.ProcessorArchitecture
$Publisher = $ManifestXml.Package.Identity.Publisher

# Localizar herramientas del Windows 10/11 SDK
$SdkBinRoot = "C:\Program Files (x86)\Windows Kits\10\bin"
$SdkVersions = Get-ChildItem -Path $SdkBinRoot -Directory -ErrorAction Stop |
    Where-Object { $_.Name -match '^\d+\.\d+\.\d+\.\d+$' } |
    Sort-Object { [version]$_.Name } -Descending

$MakeAppx = $null
$MakePri  = $null
$SignTool = $null
foreach ($ver in $SdkVersions) {
    $candAppx = Join-Path $ver.FullName "x64\makeappx.exe"
    $candPri  = Join-Path $ver.FullName "x64\makepri.exe"
    $candSign = Join-Path $ver.FullName "x64\signtool.exe"
    if ((Test-Path $candAppx) -and (Test-Path $candPri) -and (Test-Path $candSign)) {
        $MakeAppx = $candAppx
        $MakePri  = $candPri
        $SignTool = $candSign
        Write-Host "[SDK] Usando Windows SDK $($ver.Name)"
        break
    }
}
if (-not $MakeAppx) {
    throw "No se encontraron makeappx.exe / makepri.exe / signtool.exe en $SdkBinRoot"
}

# 1. Compilar GraphitePDF.exe en release con CRT estatico (+crt-static)
if (-not $SkipCargoBuild) {
    Write-Host "[1/5] Compilando GraphitePDF (--release, +crt-static)..."
    Push-Location $RepoRoot
    try {
        $prevRustFlags = $env:RUSTFLAGS
        $env:RUSTFLAGS = "-C target-feature=+crt-static"
        & cargo build --release --package GraphitePDF
        if ($LASTEXITCODE -ne 0) { throw "cargo build fallo con codigo $LASTEXITCODE" }
    } finally {
        $env:RUSTFLAGS = $prevRustFlags
        Pop-Location
    }
} else {
    Write-Host "[1/5] Omitiendo cargo build (-SkipCargoBuild)."
}

$ExePath = Join-Path $RepoRoot "target\release\GraphitePDF.exe"
if (-not (Test-Path $ExePath)) { throw "No se encontro $ExePath" }

# 2. Preparar carpeta de staging
Write-Host "[2/5] Preparando staging en $StageDir..."
if (Test-Path $StageDir) { Remove-Item -Recurse -Force $StageDir }
New-Item -ItemType Directory -Force -Path $AssetsDir | Out-Null
New-Item -ItemType Directory -Force -Path $StoreDir  | Out-Null

Copy-Item -Path $ManifestIn -Destination (Join-Path $StageDir "AppxManifest.xml")
Copy-Item -Path $ExePath    -Destination (Join-Path $StageDir "GraphitePDF.exe")

# 3. Generar todos los assets PNG de MSIX y Store desde logo.png
Write-Host "[3/5] Generando assets PNG desde $LogoSource..."
Add-Type -AssemblyName System.Drawing

function Save-ResizedIcon {
    param(
        [System.Drawing.Image]$Source,
        [string]$OutPath,
        [int]$Width,
        [int]$Height,
        [double]$ContentScale = 1.0
    )
    $bmp = New-Object System.Drawing.Bitmap($Width, $Height, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    try {
        $g.Clear([System.Drawing.Color]::Transparent)
        $g.CompositingMode    = [System.Drawing.Drawing2D.CompositingMode]::SourceOver
        $g.CompositingQuality = [System.Drawing.Drawing2D.CompositingQuality]::HighQuality
        $g.InterpolationMode  = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
        $g.SmoothingMode      = [System.Drawing.Drawing2D.SmoothingMode]::HighQuality
        $g.PixelOffsetMode    = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality

        $minDim = [Math]::Min($Width, $Height)
        $drawSize = [Math]::Max(1, [int][Math]::Round($minDim * $ContentScale))
        $x = [int][Math]::Floor(($Width - $drawSize) / 2.0)
        $y = [int][Math]::Floor(($Height - $drawSize) / 2.0)

        $destRect = New-Object System.Drawing.Rectangle($x, $y, $drawSize, $drawSize)
        $g.DrawImage($Source, $destRect)
        $bmp.Save($OutPath, [System.Drawing.Imaging.ImageFormat]::Png)
    } finally {
        $g.Dispose()
        $bmp.Dispose()
    }
}

$srcImg = [System.Drawing.Image]::FromFile($LogoSource)
try {
    $scales = @(100, 125, 150, 200, 400)

    # StoreLogo (base 50x50)
    foreach ($s in $scales) {
        $w = [int][Math]::Round(50 * $s / 100.0)
        Save-ResizedIcon $srcImg (Join-Path $AssetsDir "StoreLogo.scale-$s.png") $w $w 1.0
    }

    # Square44x44Logo (base 44x44 + targetsize plated/unplated/lightunplated)
    foreach ($s in $scales) {
        $w = [int][Math]::Round(44 * $s / 100.0)
        Save-ResizedIcon $srcImg (Join-Path $AssetsDir "Square44x44Logo.scale-$s.png") $w $w 1.0
    }
    foreach ($t in @(16, 24, 32, 48, 256)) {
        Save-ResizedIcon $srcImg (Join-Path $AssetsDir "Square44x44Logo.targetsize-$t.png") $t $t 1.0
        Save-ResizedIcon $srcImg (Join-Path $AssetsDir "Square44x44Logo.targetsize-${t}_altform-unplated.png") $t $t 1.0
        Save-ResizedIcon $srcImg (Join-Path $AssetsDir "Square44x44Logo.targetsize-${t}_altform-lightunplated.png") $t $t 1.0
    }

    # SmallTile (base 71x71)
    foreach ($s in $scales) {
        $w = [int][Math]::Round(71 * $s / 100.0)
        Save-ResizedIcon $srcImg (Join-Path $AssetsDir "SmallTile.scale-$s.png") $w $w 0.85
    }

    # Square150x150Logo (base 150x150)
    foreach ($s in $scales) {
        $w = [int][Math]::Round(150 * $s / 100.0)
        Save-ResizedIcon $srcImg (Join-Path $AssetsDir "Square150x150Logo.scale-$s.png") $w $w 0.72
    }

    # Wide310x150Logo (base 310x150)
    foreach ($s in $scales) {
        $w = [int][Math]::Round(310 * $s / 100.0)
        $h = [int][Math]::Round(150 * $s / 100.0)
        Save-ResizedIcon $srcImg (Join-Path $AssetsDir "Wide310x150Logo.scale-$s.png") $w $h 0.72
    }

    # LargeTile (base 310x310)
    foreach ($s in $scales) {
        $w = [int][Math]::Round(310 * $s / 100.0)
        Save-ResizedIcon $srcImg (Join-Path $AssetsDir "LargeTile.scale-$s.png") $w $w 0.65
    }

    # SplashScreen (base 620x300)
    foreach ($s in $scales) {
        $w = [int][Math]::Round(620 * $s / 100.0)
        $h = [int][Math]::Round(300 * $s / 100.0)
        Save-ResizedIcon $srcImg (Join-Path $AssetsDir "SplashScreen.scale-$s.png") $w $h 0.65
    }

    # Assets adicionales para subir en Store Listings (Partner Center)
    Save-ResizedIcon $srcImg (Join-Path $StoreDir "StoreIcon_300x300.png") 300 300 1.0
    Save-ResizedIcon $srcImg (Join-Path $StoreDir "StoreIcon_1024x1024.png") 1024 1024 1.0
} finally {
    $srcImg.Dispose()
}

# 4. Generar un unico resources.pri (sin dividir en paquetes de recursos) con MakePri
Write-Host "[4/5] Generando resources.pri..."
$PriConfig = Join-Path $OutRoot "priconfig.xml"
$PriTmp    = Join-Path $OutRoot "resources.pri"
$PriOut    = Join-Path $StageDir "resources.pri"
if (Test-Path $PriTmp) { Remove-Item -Force $PriTmp }
& $MakePri createconfig /cf $PriConfig /dq es /o | Out-Null
if ($LASTEXITCODE -ne 0) { throw "makepri createconfig fallo ($LASTEXITCODE)" }

# Quitar <packaging> para que todas las escalas (100/125/150/200/400) queden en un unico resources.pri
[xml]$priXml = Get-Content -Path $PriConfig -Raw -Encoding UTF8
$pkgNode = $priXml.resources.SelectSingleNode("packaging")
if ($pkgNode) {
    [void]$priXml.resources.RemoveChild($pkgNode)
    $priXml.Save($PriConfig)
}

& $MakePri new /pr $StageDir /cf $PriConfig /mn (Join-Path $StageDir "AppxManifest.xml") /of $PriTmp /o
if ($LASTEXITCODE -ne 0) { throw "makepri new fallo ($LASTEXITCODE)" }
Copy-Item -Force $PriTmp $PriOut

# 5. Empaquetar .msix
$MsixOut = Join-Path $OutRoot "GraphitePDF_${Version}_${Arch}.msix"
Write-Host "[5/5] Empaquetando $MsixOut..."
if (Test-Path $MsixOut) { Remove-Item -Force $MsixOut }
& $MakeAppx pack /d $StageDir /p $MsixOut /o
if ($LASTEXITCODE -ne 0) { throw "makeappx pack fallo ($LASTEXITCODE)" }

Write-Host ""
Write-Host "OK: Paquete listo para Microsoft Store:" -ForegroundColor Green
Write-Host "    $MsixOut"
Write-Host "    Assets de Store Listing: $StoreDir"

# Opcional: copia firmada localmente para pruebas / sideload / WACK
if ($SignLocal) {
    $TestMsix = Join-Path $OutRoot "GraphitePDF_${Version}_${Arch}_localtest.msix"
    Copy-Item -Force $MsixOut $TestMsix

    $cert = Get-ChildItem Cert:\CurrentUser\My |
        Where-Object { $_.Subject -eq $Publisher -and $_.HasPrivateKey } |
        Sort-Object NotAfter -Descending |
        Select-Object -First 1

    if (-not $cert) {
        Write-Host "[SignLocal] Creando certificado autofirmado temporal para $Publisher..."
        $cert = New-SelfSignedCertificate `
            -Type Custom `
            -Subject $Publisher `
            -KeyUsage DigitalSignature `
            -FriendlyName "GraphitePDF Local MSIX Test" `
            -CertStoreLocation "Cert:\CurrentUser\My" `
            -TextExtension @("2.5.29.37={text}1.3.6.1.5.5.7.3.3", "2.5.29.19={text}")
    }

    & $SignTool sign /fd SHA256 /sha1 $cert.Thumbprint $TestMsix
    if ($LASTEXITCODE -ne 0) { throw "signtool fallo ($LASTEXITCODE)" }

    Write-Host ""
    Write-Host "OK: Paquete firmado para prueba local:" -ForegroundColor Cyan
    Write-Host "    $TestMsix"
    Write-Host "    Thumbprint: $($cert.Thumbprint)"
}
