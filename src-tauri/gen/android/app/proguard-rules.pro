# GOGET_MLKIT_RULES
# QR scanner (tauri-plugin-barcode-scanner -> ML Kit). ML Kit finds its internal components
# (ComponentRegistrar classes named in manifest meta-data) through reflection and ships no consumer
# rules for that. With R8 optimization on, those classes get merged/stripped and the first camera
# frame crashes the app with an NPE inside BarcodeScannerImpl.process (seen on a moto g05, Android 15).
-keep class com.google.mlkit.** { *; }
-keep class com.google.android.gms.internal.mlkit_vision_barcode.** { *; }
-keep class com.google.android.gms.internal.mlkit_vision_common.** { *; }
-keep class com.google.android.gms.internal.mlkit_common.** { *; }
-keep class com.google.firebase.components.** { *; }
-keep class * implements com.google.firebase.components.ComponentRegistrar { *; }
-keep class com.google.android.datatransport.** { *; }
-dontwarn com.google.mlkit.**
