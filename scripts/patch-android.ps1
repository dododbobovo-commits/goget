# One-time adjustments to the generated Android project (src-tauri\gen\android):
#  * network-state permissions iroh uses to pick paths / detect network changes;
#  * foreground-service permissions and the TransferService declaration;
#  * release signing falls back to the local debug key when no keystore.properties / GOGET_KEYSTORE
#    is configured (see docs/RELEASE.md);
#  * R8 keep rules for ML Kit: without them the release build crashes as soon as the QR scanner
#    analyses its first camera frame.
$ErrorActionPreference = 'Stop'
$root = Join-Path (Split-Path $PSScriptRoot -Parent) 'src-tauri\gen\android'

$manifest = Join-Path $root 'app\src\main\AndroidManifest.xml'
$m = [IO.File]::ReadAllText($manifest)
foreach ($perm in 'android.permission.ACCESS_NETWORK_STATE', 'android.permission.ACCESS_WIFI_STATE', 'android.permission.CHANGE_WIFI_MULTICAST_STATE',
  'android.permission.FOREGROUND_SERVICE', 'android.permission.FOREGROUND_SERVICE_DATA_SYNC', 'android.permission.WAKE_LOCK', 'android.permission.POST_NOTIFICATIONS') {
  if ($m -notmatch [regex]::Escape($perm)) {
    $m = $m -replace '(<manifest[^>]*>)', "`$1`n    <uses-permission android:name=`"$perm`" />"
  }
}
# Foreground service that keeps transfers alive with the screen off (TransferService.kt).
if ($m -notmatch 'GOGET_TRANSFER_SERVICE') {
  $svc = "        <!-- GOGET_TRANSFER_SERVICE: keeps transfers alive with the screen off -->`n        <service android:name=`".TransferService`" android:exported=`"false`" android:foregroundServiceType=`"dataSync`" />`n"
  $m = ([regex]'(\s*<provider)').Replace($m, ("`n" + $svc + '$1'), 1)
}
[IO.File]::WriteAllText($manifest, $m)

$gradle = Join-Path $root 'app\build.gradle.kts'
$g = [IO.File]::ReadAllText($gradle)
if ($g -notmatch 'GOGET_DEBUG_SIGNING') {
  $g = $g -replace '(getByName\("release"\)\s*\{)', "`$1`n            // GOGET_DEBUG_SIGNING: test builds only`n            signingConfig = signingConfigs.getByName(`"debug`")"
  [IO.File]::WriteAllText($gradle, $g)
}

$rules = Join-Path $root 'app\proguard-rules.pro'
$r = if (Test-Path $rules) { [IO.File]::ReadAllText($rules) } else { '' }
if ($r -notmatch 'GOGET_MLKIT_RULES') {
  $r += @'

# GOGET_MLKIT_RULES
# ML Kit finds its components through reflection and ships no consumer rules for that; R8 would
# strip/merge them and the QR scanner would crash on the first camera frame.
-keep class com.google.mlkit.** { *; }
-keep class com.google.android.gms.internal.mlkit_vision_barcode.** { *; }
-keep class com.google.android.gms.internal.mlkit_vision_common.** { *; }
-keep class com.google.android.gms.internal.mlkit_common.** { *; }
-keep class com.google.firebase.components.** { *; }
-keep class * implements com.google.firebase.components.ComponentRegistrar { *; }
-keep class com.google.android.datatransport.** { *; }
-dontwarn com.google.mlkit.**
'@
  [IO.File]::WriteAllText($rules, $r)
}
Write-Host 'Android project patched.'
