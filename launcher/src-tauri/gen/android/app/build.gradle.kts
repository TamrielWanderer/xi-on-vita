import java.util.Properties

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("rust")
}

// The game, from xi-on-anything: tools/build_android_apk.py --bundle <dir> stages its
// Java (GameActivity, BuildActivity, SDL's), its libraries and its assets there. Without
// XI_ANDROID_BUNDLE (or -Pxi.bundle) the app is the launcher alone.
val xiBundle: File? = (project.findProperty("xi.bundle") as String? ?: System.getenv("XI_ANDROID_BUNDLE"))
    ?.let { file(it) }?.takeIf { it.resolve("bundle.json").isFile }

val tauriProperties = Properties().apply {
    val propFile = file("tauri.properties")
    if (propFile.exists()) {
        propFile.inputStream().use { load(it) }
    }
}

android {
    compileSdk = 36
    buildToolsVersion = "36.0.0" // the SDK the xi-on-anything launcher fetches has this one
    namespace = "com.rubymatrix.xionanything"
    defaultConfig {
        manifestPlaceholders["usesCleartextTraffic"] = "false"
        applicationId = "com.rubymatrix.xionanything"
        minSdk = 29 // the game's ELF TLS (xi-on-anything's --native-tls)
        targetSdk = 36
        versionCode = tauriProperties.getProperty("tauri.android.versionCode", "1").toInt()
        versionName = tauriProperties.getProperty("tauri.android.versionName", "1.0")
    }
    buildTypes {
        getByName("debug") {
            manifestPlaceholders["usesCleartextTraffic"] = "true"
            isDebuggable = true
            isJniDebuggable = true
            isMinifyEnabled = false
            packaging {                jniLibs.keepDebugSymbols.add("*/arm64-v8a/*.so")
                jniLibs.keepDebugSymbols.add("*/armeabi-v7a/*.so")
                jniLibs.keepDebugSymbols.add("*/x86/*.so")
                jniLibs.keepDebugSymbols.add("*/x86_64/*.so")
            }
        }
        getByName("release") {
            isMinifyEnabled = true
            proguardFiles(
                *fileTree(".") { include("**/*.pro") }
                    .plus(getDefaultProguardFile("proguard-android-optimize.txt"))
                    .toList().toTypedArray()
            )
        }
    }
    kotlinOptions {
        jvmTarget = "1.8"
    }
    buildFeatures {
        buildConfig = true
    }
    if (xiBundle != null) {
        sourceSets.getByName("main") {
            java.srcDir(xiBundle.resolve("java"))
            jniLibs.srcDir(xiBundle.resolve("jniLibs"))
            assets.srcDir(xiBundle.resolve("assets"))
        }
    }
    // the phone's compiler and Python are run as programs, so they must be on disk in the native
    // library folder (the one place an app may run a program from), not left in the APK
    packaging {
        jniLibs.useLegacyPackaging = true
    }
    // aapt's default also drops directories named _*, which the game's Python library has
    androidResources {
        ignoreAssetsPattern = "!.svn:!.git:!.DS_Store:!__pycache__"
    }
}

rust {
    rootDirRel = "../../../"
}

dependencies {
    implementation("androidx.webkit:webkit:1.14.0")
    implementation("androidx.appcompat:appcompat:1.7.1")
    implementation("androidx.activity:activity-ktx:1.10.1")
    implementation("com.google.android.material:material:1.12.0")
    implementation("androidx.lifecycle:lifecycle-process:2.10.0")
    testImplementation("junit:junit:4.13.2")
    androidTestImplementation("androidx.test.ext:junit:1.1.4")
    androidTestImplementation("androidx.test.espresso:espresso-core:3.5.0")
}

apply(from = "tauri.build.gradle.kts")