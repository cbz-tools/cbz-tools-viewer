param(
  [Parameter(Mandatory = $true)]
  [string]$Version,

  [Parameter(Mandatory = $true)]
  [string]$Workspace,

  [Parameter(Mandatory = $true)]
  [string]$OutputDir
)

$ErrorActionPreference = "Stop"

$packageName = "cbz-tools-viewer-$Version-windows-x64"
$zipPath = Join-Path $OutputDir "$packageName.zip"
$vcpkgRoot = if ([string]::IsNullOrWhiteSpace($env:VCPKG_ROOT)) { "C:\vcpkg" } else { $env:VCPKG_ROOT }
$ffmpegShareDir = Join-Path $vcpkgRoot "installed/x64-windows/share/ffmpeg"

if ($Version -notmatch '^[A-Za-z0-9][A-Za-z0-9._+-]*$') { throw "Invalid package version: $Version" }
$spdxPath = Join-Path $ffmpegShareDir "vcpkg.spdx.json"
$spdx = Get-Content -LiteralPath $spdxPath -Raw | ConvertFrom-Json
$ffmpeg = @($spdx.packages | Where-Object name -eq "ffmpeg")
if ($ffmpeg.Count -ne 1 -or $ffmpeg[0].versionInfo -ne "9.0.3" -or
    $ffmpeg[0].licenseConcluded -ne "LGPL-2.1-or-later") {
  throw "Release packaging requires the FFmpeg 9.0.3 LGPL SDK; found $($ffmpeg.versionInfo) under $vcpkgRoot"
}

$runtimeDir = Join-Path $Workspace "target/release"
$corePath = Join-Path $runtimeDir "cbz-viewer-core.exe"
if (!(Test-Path -LiteralPath $corePath -PathType Leaf)) {
  throw "The core executable used as the launcher's embedded input is missing: $corePath"
}
if (!(Test-Path -LiteralPath (Join-Path $runtimeDir "dav1d.dll") -PathType Leaf)) {
  throw "The dav1d runtime used as the launcher's embedded input is missing"
}
$allowedFfmpegRegex = '^(avcodec|avformat|avutil|swresample|swscale)-\d+\.dll$'
$ffmpegDlls = @(Get-ChildItem -LiteralPath $runtimeDir -File -ErrorAction SilentlyContinue |
  Where-Object { $_.Name -match '^(av|sw).+\.dll$' })
$unexpectedFfmpegDlls = @($ffmpegDlls | Where-Object { $_.Name -notmatch $allowedFfmpegRegex })
if ($unexpectedFfmpegDlls.Count -gt 0) {
  throw "Unexpected FFmpeg runtime DLLs in release directory: $($unexpectedFfmpegDlls.Name -join ', ')"
}

foreach ($component in @('avcodec', 'avformat', 'avutil', 'swresample', 'swscale')) {
  $matches = @(Get-ChildItem -LiteralPath $runtimeDir -Filter "$component-*.dll" -File -ErrorAction SilentlyContinue |
    Where-Object { $_.Name -match $allowedFfmpegRegex })
  if ($matches.Count -ne 1) {
    throw "Expected exactly one staged FFmpeg runtime DLL for $component, found $($matches.Count)"
  }
  $sdkDll = Join-Path $vcpkgRoot "installed/x64-windows/bin/$($matches[0].Name)"
  if ((Get-FileHash -LiteralPath $matches[0].FullName).Hash -ne (Get-FileHash -LiteralPath $sdkDll).Hash) {
    throw "Release DLL $($matches[0].Name) differs from the FFmpeg 9.0.3 SDK; rebuild before packaging"
  }
}

$files = [ordered]@{
  "cbz-viewer.exe" = Join-Path $runtimeDir "cbz-viewer.exe"
  "README.md" = Join-Path $Workspace "README.md"
  "README.ja.md" = Join-Path $Workspace "README.ja.md"
  "THIRDPARTY_LICENSES.md" = Join-Path $Workspace "THIRDPARTY_LICENSES.md"
  "LICENSE" = Join-Path $Workspace "LICENSE"
  "third_party/dav1d/LICENSE" = Join-Path $Workspace "third_party/dav1d/LICENSE"
  "third_party/ffmpeg/copyright" = Join-Path $ffmpegShareDir "copyright"
  "third_party/ffmpeg/vcpkg.spdx.json" = $spdxPath
}
New-Item -ItemType Directory -Force -Path $OutputDir | Out-Null
$tempZip = "$zipPath.$([guid]::NewGuid().ToString('N')).tmp"
try {
  $archive = [IO.Compression.ZipFile]::Open($tempZip, [IO.Compression.ZipArchiveMode]::Create)
  try {
    [void]$archive.CreateEntry("$packageName/third_party/")
    foreach ($entry in $files.GetEnumerator()) {
      [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive, $entry.Value, "$packageName/$($entry.Key)")
    }
  }
  finally { $archive.Dispose() }
  [IO.File]::Move($tempZip, $zipPath, $true)
}
finally {
  if (Test-Path -LiteralPath $tempZip -PathType Leaf) { Remove-Item -LiteralPath $tempZip -Force }
}
