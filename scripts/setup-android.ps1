# Installs everything needed to build the GoGet Android app on Windows (idempotent).
#   powershell -ExecutionPolicy Bypass -File scripts\setup-android.ps1
# JDK 17 (Temurin) via winget, Android command-line tools, SDK platform 36, build-tools,
# platform-tools, NDK 29 and the Rust Android targets. Sets JAVA_HOME / ANDROID_HOME / NDK_HOME
# for the current user. Accepting the Android SDK licenses is part of the install.
$ErrorActionPreference = 'Stop'
$sdk = Join-Path $env:LOCALAPPDATA 'Android\Sdk'
$ndkVersion = '29.0.13846066'
$cmdlineTools = 'https://dl.google.com/android/repository/commandlinetools-win-16111833_latest.zip'

$jdk = Get-ChildItem 'C:\Program Files\Eclipse Adoptium' -Directory -Filter 'jdk-17*' -ErrorAction SilentlyContinue | Sort-Object Name | Select-Object -Last 1
if (-not $jdk) {
  winget install --id EclipseAdoptium.Temurin.17.JDK -e --silent --accept-package-agreements --accept-source-agreements
  $jdk = Get-ChildItem 'C:\Program Files\Eclipse Adoptium' -Directory -Filter 'jdk-17*' | Sort-Object Name | Select-Object -Last 1
}
$env:JAVA_HOME = $jdk.FullName
$env:Path = "$($jdk.FullName)\bin;$env:Path"
Write-Host "JDK: $env:JAVA_HOME"

$sm = "$sdk\cmdline-tools\latest\bin\sdkmanager.bat"
if (-not (Test-Path $sm)) {
  $tmp = Join-Path $env:TEMP 'goget-android'
  New-Item -ItemType Directory -Force $tmp, "$sdk\cmdline-tools" | Out-Null
  Invoke-WebRequest $cmdlineTools -OutFile "$tmp\cmdline-tools.zip" -UseBasicParsing
  Expand-Archive "$tmp\cmdline-tools.zip" -DestinationPath $tmp -Force
  Move-Item "$tmp\cmdline-tools" "$sdk\cmdline-tools\latest"
}

$yes = ('y' + [Environment]::NewLine) * 40
$yes | & $sm --sdk_root=$sdk --licenses | Out-Null
# Package ids contain ';', which cmd.exe (sdkmanager is a .bat) would split on — pass them via a file.
$pkgFile = Join-Path $env:TEMP 'goget-android-packages.txt'
@('platform-tools', 'platforms;android-36', 'build-tools;36.0.0', "ndk;$ndkVersion") | Set-Content -Encoding ascii $pkgFile
$yes | & $sm --sdk_root=$sdk "--package_file=$pkgFile"
if ($LASTEXITCODE -ne 0) { throw "sdkmanager failed ($LASTEXITCODE)" }
foreach ($need in @("platforms\android-36", "build-tools\36.0.0", "ndk\$ndkVersion")) {
  if (-not (Test-Path (Join-Path $sdk $need))) { throw "missing $need after install" }
}

& "$env:USERPROFILE\.cargo\bin\rustup.exe" target add aarch64-linux-android armv7-linux-androideabi i686-linux-android x86_64-linux-android

[Environment]::SetEnvironmentVariable('JAVA_HOME', $jdk.FullName, 'User')
[Environment]::SetEnvironmentVariable('ANDROID_HOME', $sdk, 'User')
[Environment]::SetEnvironmentVariable('NDK_HOME', "$sdk\ndk\$ndkVersion", 'User')
Write-Host 'Android toolchain ready.' -ForegroundColor Green
