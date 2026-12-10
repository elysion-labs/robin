plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

android {
    namespace = "labs.elysion.robin"
    compileSdk = 35

    defaultConfig {
        applicationId = "labs.elysion.robin"
        minSdk = 29 // Android 10+ for WIFI_MODE_FULL_LOW_LATENCY & mediaPlayback FGS
        targetSdk = 35
        versionCode = 1
        versionName = "0.1.0"
    }

    buildTypes {
        release {
            isMinifyEnabled = false
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    kotlinOptions {
        jvmTarget = "17"
    }

    // Native Rust libraries built with:
    // cargo ndk -t arm64-v8a -o apps/mobile-android/android/app/src/main/jniLibs build --release -p robin-mobile-android
    sourceSets["main"].jniLibs.srcDirs("src/main/jniLibs")
}

dependencies {
    implementation("androidx.core:core-ktx:1.15.0")
    implementation("androidx.appcompat:appcompat:1.7.0")
}
