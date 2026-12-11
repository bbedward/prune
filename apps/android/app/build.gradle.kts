plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.compose)
}

val root = rootDir.resolve("../..")

/** The workspace's version, which scripts/release-version.sh writes into Cargo.toml. */
val cargoVersion: String = root.resolve("Cargo.toml").readLines()
    .first { it.startsWith("version = ") }.substringAfter('"').substringBefore('"')

/** 0.1.42 is 1_0042: each release's code is above the one before. */
val cargoVersionCode: Int = cargoVersion.split('.').map { it.toIntOrNull() ?: 0 }.let { (major, minor, patch) ->
    major * 1_000_000 + minor * 10_000 + patch
}

/** A release's signing, from the variables CI is given; without them a release is signed for debugging. */
val keystore: String? = System.getenv("ANDROID_KEYSTORE_PATH")?.takeIf { it.isNotEmpty() }

android {
    namespace = "eat.prune.android"
    compileSdk = 37
    ndkVersion = "28.2.13676358"

    defaultConfig {
        applicationId = "eat.prune.android"
        minSdk = 29
        targetSdk = 36
        versionName = cargoVersion
        versionCode = cargoVersionCode
        ndk { abiFilters += listOf("arm64-v8a", "x86_64") }
    }

    signingConfigs {
        if (keystore != null) {
            create("release") {
                storeFile = file(keystore)
                storePassword = System.getenv("ANDROID_KEYSTORE_PASSWORD")
                keyAlias = System.getenv("ANDROID_KEY_ALIAS")
                keyPassword = System.getenv("ANDROID_KEY_PASSWORD")
            }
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

    buildFeatures {
        compose = true
        buildConfig = true
    }

    packaging {
        resources.excludes += "/META-INF/{AL2.0,LGPL2.1}"
    }

    testOptions {
        // The commands the Rust side pins, which CommandsTest compares with what the app sends.
        unitTests.all { it.systemProperty("prune.commands", root.resolve("crates/prune-mobile/tests/fixtures/commands.json").path) }
    }
}

kotlin {
    jvmToolchain(21)
}

/** Builds the Rust core into src/main/jniLibs. `-Pprune.skipCore` keeps the one built last. */
val skipCore = providers.gradleProperty("prune.skipCore").isPresent
val buildCore = tasks.register<Exec>("buildCore") {
    workingDir = rootDir
    commandLine("scripts/build-core.sh")
    enabled = !skipCore
}
tasks.named("preBuild") { dependsOn(buildCore) }

dependencies {
    implementation(platform(libs.compose.bom))
    implementation(libs.compose.ui)
    implementation(libs.compose.foundation)
    implementation(libs.compose.material3)
    implementation(libs.compose.icons)
    implementation(libs.androidx.core)
    implementation(libs.androidx.activity.compose)
    implementation(libs.androidx.lifecycle.process)
    implementation(libs.androidx.lifecycle.runtime.compose)
    implementation(libs.coil.compose)
    implementation(libs.coil.network)
    implementation(libs.coroutines)
    implementation(libs.serialization.json)
    implementation(libs.media3.session)
    implementation(libs.media3.common)

    testImplementation(libs.junit)
}
