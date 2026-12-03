# Builds the GoGet Android APK (arm64) on Windows.
#   powershell -ExecutionPolicy Bypass -File scripts\build-android.ps1
# Requires scripts\setup-android.ps1 to have run once.
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)

foreach ($v in 'JAVA_HOME', 'ANDROID_HOME', 'NDK_HOME') {
  $val = [Environment]::GetEnvironmentVariable($v, 'User')
  if (-not $val) { throw "$v is not set - run scripts\setup-android.ps1 first" }
  Set-Item "env:$v" $val
}
$env:Path = "$env:JAVA_HOME\bin;$env:USERPROFILE\.cargo\bin;$env:Path"

if (-not (Test-Path 'src-tauri\gen\android')) {
  npx tauri android init --ci
  if ($LASTEXITCODE -ne 0) { throw 'tauri android init failed' }
  & (Join-Path $PSScriptRoot 'patch-android.ps1')
}

$started = Get-Date
npx tauri android build --apk --target aarch64 --ci
if ($LASTEXITCODE -ne 0) {
  # Without Windows Developer Mode the CLI cannot symlink the Rust library into jniLibs.
  # The library itself is already built (frontend embedded) — copy it and run Gradle directly.
  $so = 'src-tauri\target\aarch64-linux-android\release\libgoget_lib.so'
  if (-not (Test-Path $so) -or (Get-Item $so).LastWriteTime -lt $started) { throw 'tauri android build failed' }
  Write-Host 'Symlink not permitted - copying the library and running Gradle directly.' -ForegroundColor Yellow
  $jni = 'src-tauri\gen\android\app\src\main\jniLibs\arm64-v8a'
  New-Item -ItemType Directory -Force $jni | Out-Null
  Remove-Item "$jni\libgoget_lib.so" -Force -ErrorAction SilentlyContinue
  Copy-Item $so "$jni\libgoget_lib.so"
  Push-Location 'src-tauri\gen\android'
  try {
    .\gradlew.bat assembleArm64Release -x rustBuildArm64Release --console=plain
    if ($LASTEXITCODE -ne 0) { throw 'gradle build failed' }
  } finally { Pop-Location }
}

$apk = Get-ChildItem 'src-tauri\gen\android\app\build\outputs\apk' -Recurse -Filter *.apk | Sort-Object LastWriteTime | Select-Object -Last 1
New-Item -ItemType Directory -Force dist-android | Out-Null
Copy-Item $apk.FullName 'dist-android\GoGet-arm64.apk' -Force
Write-Host "APK: $((Resolve-Path 'dist-android\GoGet-arm64.apk').Path)" -ForegroundColor Green
