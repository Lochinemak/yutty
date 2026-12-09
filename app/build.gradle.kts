/**
 * The version comes from the release tag: CI passes `-Pyutty.version=1.2.3`
 * for tag `v1.2.3`. Local builds are `0.0.0-dev`.
 */
val appVersion: String = (findProperty("yutty.version") as String?)?.removePrefix("v") ?: "0.0.0-dev"
val appVersionCode: Int = Regex("""^(\d+)\.(\d+)\.(\d+)$""").matchEntire(appVersion)
    ?.destructured
    ?.let { (major, minor, patch) ->
        require(minor.toInt() < 1000 && patch.toInt() < 1000) { "version part over 999: $appVersion" }
        major.toInt() * 1_000_000 + minor.toInt() * 1_000 + patch.toInt()
    }
    ?: 1

/**
 * Release signing, only where the key is: CI writes the keystore from a
 * secret and passes its location and passwords in these variables. Without
 * them a release build comes out unsigned.
 */
val releaseKeystore: String? = System.getenv("YUTTY_KEYSTORE")?.takeIf { it.isNotBlank() }

plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.compose)
    alias(libs.plugins.kotlin.serialization)
    alias(libs.plugins.baselineprofile)
}

android {
    namespace = "xyz.n631023.yutty"
    // Compose 1.13 and termlib 0.4 require compileSdk 37.1.
    compileSdk {
        version = release(37) {
            minorApiLevel = 1
        }
    }
    // The NDK whose llvm-strip shrinks the packaged .so files. Without it AGP
    // looks for its own default NDK and, where that is missing (CI),
    // packages every library unstripped.
    ndkVersion = libs.versions.ndk.get()

    defaultConfig {
        applicationId = "xyz.n631023.yutty"
        minSdk = 26
        targetSdk = 36
        versionCode = appVersionCode
        versionName = appVersion

        // The Rust core is built for these two only (see core/build.gradle.kts).
        ndk {
            abiFilters += listOf("arm64-v8a", "x86_64")
        }
    }

    signingConfigs {
        if (releaseKeystore != null) {
            create("release") {
                storeFile = file(releaseKeystore)
                storePassword = System.getenv("YUTTY_KEYSTORE_PASSWORD")
                keyAlias = System.getenv("YUTTY_KEY_ALIAS")
                keyPassword = System.getenv("YUTTY_KEY_PASSWORD")
            }
        }
    }

    buildTypes {
        release {
            if (releaseKeystore != null) signingConfig = signingConfigs.getByName("release")
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
        }
        // Release code, debug-signed and profileable: the build to measure
        // performance on (debug Compose is several times slower).
        create("profiling") {
            initWith(getByName("release"))
            signingConfig = signingConfigs.getByName("debug")
            matchingFallbacks += "release"
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    buildFeatures {
        compose = true
        buildConfig = true
    }
}

dependencies {
    implementation(project(":core"))

    implementation(platform(libs.compose.bom))
    implementation(libs.compose.ui)
    implementation(libs.compose.material3)
    implementation(libs.compose.ui.tooling.preview)
    debugImplementation(libs.compose.ui.tooling)

    implementation(libs.androidx.core.ktx)
    implementation(libs.androidx.activity.compose)
    implementation(libs.androidx.lifecycle.runtime.compose)
    implementation(libs.androidx.lifecycle.viewmodel.compose)
    implementation(libs.androidx.metrics.performance)
    implementation(libs.androidx.profileinstaller)
    implementation(libs.termlib)
    implementation(libs.compose.material.icons.core)
    implementation(libs.navigation3.runtime)
    implementation(libs.navigation3.ui)
    implementation(libs.androidx.lifecycle.viewmodel.navigation3)
    implementation(libs.kotlinx.serialization.core)
    implementation(libs.kotlinx.serialization.json)
    implementation(libs.play.services.auth)
    implementation(libs.androidx.biometric)

    testImplementation(libs.junit)
    baselineProfile(project(":benchmark"))
}
