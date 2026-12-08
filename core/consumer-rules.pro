# JNA reflects over its own classes and over UniFFI's generated structures.
-keep class com.sun.jna.** { *; }
-keepclassmembers class * extends com.sun.jna.** { public *; }
-keep class xyz.n631023.yutty.core.** { *; }
-dontwarn java.awt.**
