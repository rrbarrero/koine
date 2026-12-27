# Keep kotlinx.serialization generated serializers
-keepattributes *Annotation*, InnerClasses
-dontnote kotlinx.serialization.AnnotationsKt
-keepclassmembers class kotlinx.serialization.json.** {
    *** Companion;
}
-keepclasseswithmembers class kotlinx.serialization.json.** {
    kotlinx.serialization.KSerializer serializer(...);
}
-keep,includedescriptorclasses class dev.koine.android.data.model.**$$serializer { *; }
-keepclassmembers class dev.koine.android.data.model.** {
    *** Companion;
}
-keepclasseswithmembers class dev.koine.android.data.model.** {
    kotlinx.serialization.KSerializer serializer(...);
}
