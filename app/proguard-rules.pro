# Add project specific ProGuard rules here.
# You can control the set of applied configuration files using the
# proguardFiles setting in build.gradle.
#
# For more details, see
#   http://developer.android.com/guide/developing/tools/proguard.html

# disable obfuscation
-dontobfuscate

# Keep JNI interface
-keep class org.fcitx.fcitx5.android.core.* { *; }
-keep class org.fcitx.fcitx5.android.data.pinyin.customphrase.PinyinCustomPhrase {
    public <init>(...);
}

# Keep dependency magic
-keep class ** extends org.mechdancer.dependency.Component {
    int hashCode();
    boolean equals(java.lang.Object);
}

# Keep EchoIME WorkManager workers, JNI bridges, @Keep listeners, and kotlinx.serialization DTOs
-keep class org.fcitx.fcitx5.android.echoime.ai.EchoLocalPredictor { *; }
-keep class org.fcitx.fcitx5.android.echoime.sync.RimeSyncWorker {
    public <init>(...);
}
-keep class org.fcitx.fcitx5.android.echoime.** {
    @androidx.annotation.Keep *;
}
-keepclasseswithmembers class org.fcitx.fcitx5.android.echoime.**$Companion {
    kotlinx.serialization.KSerializer serializer(...);
}

# Keep sherpa-onnx Kotlin JNI bridge classes & fields
-keep class com.k2fsa.sherpa.onnx.** { *; }

# remove kotlin null checks
-processkotlinnullchecks remove

# Uncomment this to preserve the line number information for
# debugging stack traces.
-keepattributes SourceFile,LineNumberTable

# If you keep the line number information, uncomment this to
# hide the original source file name.
#-renamesourcefileattribute SourceFile
