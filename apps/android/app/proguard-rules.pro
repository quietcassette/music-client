# UniFFI generated Kotlin uses JNA (reflection + native callbacks).
-keep class com.sun.jna.** { *; }
-keep class uniffi.** { *; }
-keepclassmembers class * extends com.sun.jna.** { public *; }
-dontwarn java.awt.**
-dontwarn com.sun.jna.**
# Foreign-trait implementers (e.g. KeystoreCipher) are invoked from native code through JNA callbacks.
-keep class * implements uniffi.** { *; }
-keepattributes *Annotation*,Signature,InnerClasses,EnclosingMethod
# Media3 ships its own consumer rules; PlaybackService/MediaButtonReceiver are kept via the manifest.
