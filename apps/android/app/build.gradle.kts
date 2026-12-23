import java.util.Properties

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.plugin.compose")
}

// The release key lies outside the repository: `keystore.properties` with storeFile (beside it), storePassword, keyAlias and keyPassword.
// Without it a release build gets the debug key, which is fine for trying it out and useless for updates.
val signing = File(System.getenv("MUSIC_SIGNING") ?: "${System.getProperty("user.home")}/Music-app-signing", "keystore.properties")

android {
    namespace = "dev.music.client"
    compileSdk { version = release(37) { minorApiLevel = 1 } }

    defaultConfig {
        applicationId = "dev.music.client"
        minSdk = 28
        targetSdk = 36
        versionCode = 11
        versionName = "0.4.1"
        // arm64-v8a only (REQUIREMENTS.md 30.2): the Rust library is built for this ABI alone.
        ndk { abiFilters += "arm64-v8a" }
    }

    signingConfigs {
        if (signing.isFile) create("release") {
            val p = Properties().apply { signing.inputStream().use(::load) }
            storeFile = signing.resolveSibling(p.getProperty("storeFile"))
            storePassword = p.getProperty("storePassword")
            keyAlias = p.getProperty("keyAlias")
            keyPassword = p.getProperty("keyPassword")
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
            signingConfig = signingConfigs.findByName("release") ?: signingConfigs.getByName("debug")
        }
    }

    buildFeatures { compose = true }

    lint {
        // Kotlin's own opt-in check already enforces @OptIn(UnstableApi); lint's androidx variant does not
        // recognise Kotlin file-level @OptIn.
        disable += "UnsafeOptInUsageError"
    }

    sourceSets.getByName("main").kotlin.directories.add("build/generated/uniffi/kotlin")

    testOptions {
        unitTests.isIncludeAndroidResources = true
        unitTests.all {
            // Host JVM tests load the real Rust library (built for the host) through the generated UniFFI bindings.
            it.jvmArgs("--add-opens=java.base/jdk.internal.ref=ALL-UNNAMED", "--add-exports=java.base/jdk.internal.ref=ALL-UNNAMED", "--enable-native-access=ALL-UNNAMED")
            it.systemProperty("jna.library.path", rootProject.projectDir.resolve("../../target/debug").absolutePath)
        }
    }

    packaging {
        jniLibs.useLegacyPackaging = false
        resources.excludes += "/META-INF/{AL2.0,LGPL2.1}"
    }
}

dependencies {
    val media3 = "1.11.1"
    implementation("androidx.media3:media3-exoplayer:$media3")
    implementation("androidx.media3:media3-session:$media3")
    implementation("androidx.media3:media3-datasource:$media3")
    implementation("androidx.media3:media3-database:$media3")

    implementation(platform("androidx.compose:compose-bom:2026.12.00"))
    implementation("androidx.compose.ui:ui")
    implementation("androidx.compose.material3:material3")
    implementation("androidx.compose.foundation:foundation")
    implementation("androidx.compose.material:material-icons-core")
    implementation("androidx.compose.material:material-icons-extended") // R8 strips unused icons
    implementation("io.coil-kt.coil3:coil-compose:3.7.0")
    implementation("io.coil-kt.coil3:coil-network-okhttp:3.7.0")
    implementation("androidx.activity:activity-compose:1.13.0")
    implementation("androidx.lifecycle:lifecycle-viewmodel-compose:2.11.1")
    implementation("androidx.lifecycle:lifecycle-runtime-compose:2.11.1")
    implementation("androidx.core:core-ktx:1.19.1")
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-android:1.11.0")
    implementation("com.google.guava:guava:33.4.8-android")
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-guava:1.11.0")
    implementation("net.java.dev.jna:jna:5.19.1@aar")

    // Draws the real screens on this PC (ScreensTest); never part of the app.
    testImplementation("org.robolectric:robolectric:4.18.1")
    testImplementation("androidx.media3:media3-test-utils:$media3")
    testImplementation("net.java.dev.jna:jna-platform:5.19.1")
    testImplementation("junit:junit:4.13.2")
    testImplementation("net.java.dev.jna:jna:5.19.1")
}
