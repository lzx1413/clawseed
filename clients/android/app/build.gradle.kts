import java.time.LocalDate
import java.util.Properties

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.plugin.compose")
    id("org.jetbrains.kotlin.plugin.serialization")
}

val buildDate: String = LocalDate.now().toString()
val prootRuntimeManifestUrl = providers.gradleProperty("prootRuntimeManifestUrl").orNull ?: ""
val prootRuntimePublisherKeyId = providers.gradleProperty("prootRuntimePublisherKeyId").orNull ?: ""
val prootRuntimePublisherKey = providers.gradleProperty("prootRuntimePublisherKey").orNull ?: ""
val prootRuntimeAllowUnsigned = providers.gradleProperty("prootRuntimeAllowUnsigned").orNull == "true"

// Which ABI's staged Linux runtime bundle goes into the APK. Stage it first with
// tools/build-proot-runtime.sh <abi> and tools/package-proot-bootstrap.sh <dir> <abi>.
// Only one ABI's assets can be bundled: they share the clawseed-runtime asset path.
val runtimeAbi = providers.gradleProperty("runtimeAbi").orNull ?: "arm64-v8a"
val runtimeBundleDir = rootProject.file(
    "../../build/proot-runtime-" + (if (runtimeAbi == "arm64-v8a") "arm64" else runtimeAbi) + "/packaged",
)
val localProperties = Properties().apply {
    val file = rootProject.file("local.properties")
    if (file.exists()) {
        file.inputStream().use { input -> load(input) }
    }
}

fun signingProperty(localName: String, envName: String): String? {
    return localProperties.getProperty(localName)
        ?: providers.environmentVariable(envName).orNull
}

val releaseStoreFile = signingProperty("android.injected.signing.store.file", "ANDROID_KEYSTORE_PATH")
val releaseStorePassword = signingProperty("android.injected.signing.store.password", "ANDROID_KEYSTORE_PASSWORD")
val releaseKeyAlias = signingProperty("android.injected.signing.key.alias", "ANDROID_KEY_ALIAS")
val releaseKeyPassword = signingProperty("android.injected.signing.key.password", "ANDROID_KEY_PASSWORD")
val hasReleaseSigning = listOf(
    releaseStoreFile,
    releaseStorePassword,
    releaseKeyAlias,
    releaseKeyPassword,
).all { !it.isNullOrBlank() }

android {
    namespace = "dev.clawseed.demo"
    compileSdk = 37

    // AGP 9.1 / Gradle 9.3.1 cannot serialize the Kotlin 2.4 dependency
    // constraints for SDK metadata. Omit this optional metadata; dependency
    // compatibility checks, compilation and lint still run normally.
    dependenciesInfo {
        includeInApk = false
        includeInBundle = false
    }

    defaultConfig {
        applicationId = "dev.clawseed.demo"
        // Isolate component instrumentation from the user's installed app and data.
        if (providers.gradleProperty("uiComponentTests").orNull == "true") {
            applicationIdSuffix = ".uitest"
        }
        minSdk = 26
        targetSdk = 37
        versionCode = 33
        versionName = "2.5.1"
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
        buildConfigField("String", "BUILD_DATE", "\"$buildDate\"")
        buildConfigField("String", "SDK_VERSION", "\"0.8.0\"")
        buildConfigField("String", "PROOT_RUNTIME_MANIFEST_URL", "\"$prootRuntimeManifestUrl\"")
        buildConfigField("String", "PROOT_RUNTIME_PUBLISHER_KEY_ID", "\"$prootRuntimePublisherKeyId\"")
        buildConfigField("String", "PROOT_RUNTIME_PUBLISHER_KEY", "\"$prootRuntimePublisherKey\"")
        buildConfigField("boolean", "PROOT_RUNTIME_ALLOW_UNSIGNED", prootRuntimeAllowUnsigned.toString())
    }

    signingConfigs {
        if (hasReleaseSigning) {
            create("release") {
                storeFile = rootProject.file(releaseStoreFile!!)
                storePassword = releaseStorePassword
                keyAlias = releaseKeyAlias
                keyPassword = releaseKeyPassword
            }
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = false
            if (hasReleaseSigning) {
                signingConfig = signingConfigs.getByName("release")
            } else {
                logger.warn("Release signing is not configured; release APK will be unsigned.")
            }
        }
    }

    testBuildType = providers.gradleProperty("attachmentTestBuildType").getOrElse("debug")

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    buildFeatures {
        compose = true
        buildConfig = true
    }

    // Generated, ignored artifacts; build-proot-runtime.sh + package-proot-bootstrap.sh
    // and build-tawcroot.py.
    sourceSets.getByName("main") {
        assets.srcDir(runtimeBundleDir.resolve("assets"))
        jniLibs.srcDir(runtimeBundleDir.resolve("jniLibs"))
    }
    androidResources { noCompress += listOf("xz", "gz") }

    packaging {
        // Extract libclawseed.so to nativeLibraryDir so we can exec() it as a process.
        // Without this, AGP leaves .so files uncompressed inside the APK (Android 6+ default),
        // and ProcessBuilder cannot launch a binary from inside a zip file.
        jniLibs {
            useLegacyPackaging = true
            keepDebugSymbols += listOf("**/libtawcroot.so", "**/libproot.so", "**/libproot-loader.so",
                "**/libtalloc.so", "**/libandroid-shmem.so")
        }
    }
}

// A previously staged runtime can predate the tawcroot launcher.
val bundledRuntime = runtimeBundleDir
tasks.matching { it.name == "preReleaseBuild" }.configureEach {
    doFirst {
        if (bundledRuntime.resolve("assets/clawseed-runtime/manifest.json").isFile) {
            check(bundledRuntime.resolve("jniLibs/$runtimeAbi/libtawcroot.so").length() > 0) {
                "Rebuild the bundled runtime inputs with tools/build-tawcroot.py and tools/package-proot-bootstrap.sh"
            }
        }
    }
}

androidComponents {
    beforeVariants(selector().withBuildType("release")) { variantBuilder ->
        (variantBuilder as com.android.build.api.variant.HasUnitTestBuilder).enableUnitTest = true
    }
}

dependencies {
    implementation(project(":sdk:embedded"))

    implementation("androidx.core:core-ktx:1.16.0")
    implementation("androidx.exifinterface:exifinterface:1.3.7")
    // Apache-2.0; Java-only text extraction, no additional native ABI dependency.
    implementation("com.tom-roush:pdfbox-android:2.0.27.0")
    implementation("androidx.activity:activity-compose:1.10.1")
    implementation("androidx.documentfile:documentfile:1.0.1")

    val composeBom = platform("androidx.compose:compose-bom:2026.04.01")
    implementation(composeBom)
    implementation("androidx.compose.ui:ui")
    implementation("androidx.compose.ui:ui-tooling-preview")
    implementation("androidx.compose.material3:material3")
    // Haze Glass provides source-backed blur, tint, lighting and refraction.
    implementation("dev.chrisbanes.haze:haze:2.1.0")
    implementation("dev.chrisbanes.haze:haze-glass:2.1.0")
    implementation("dev.chrisbanes.haze:haze-glass-material3:2.1.0")
    debugImplementation("androidx.compose.ui:ui-tooling")

    // Navigation
    implementation("androidx.navigation:navigation-compose:2.9.0")

    // ViewModel
    implementation("androidx.lifecycle:lifecycle-viewmodel-compose:2.9.0")
    implementation("androidx.lifecycle:lifecycle-runtime-compose:2.9.0")

    // Material Icons (core only to control APK size)
    implementation("androidx.compose.material:material-icons-core")


    // Coroutines for ClawseedService background work
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-android:1.9.0")

    // OkHttp for REST API
    implementation("com.squareup.okhttp3:okhttp:4.12.0")

    // DataStore (本地持久化)
    implementation("androidx.datastore:datastore-preferences:1.1.4")

    // kotlinx-serialization (for tool JSON building)
    implementation("org.jetbrains.kotlinx:kotlinx-serialization-json:1.7.3")
    implementation("org.tomlj:tomlj:1.1.1")

    // Rich agent replies: cached images plus audio/video playback.
    implementation("io.coil-kt.coil3:coil-compose:3.3.0")
    implementation("io.coil-kt.coil3:coil-network-okhttp:3.3.0")
    implementation("androidx.media3:media3-exoplayer:1.7.1")
    implementation("androidx.media3:media3-ui:1.7.1")

    androidTestImplementation(composeBom)
    androidTestImplementation("androidx.compose.ui:ui-test-junit4")
    androidTestImplementation("androidx.test.espresso:espresso-core:3.7.0")
    debugImplementation("androidx.compose.ui:ui-test-manifest")
    androidTestImplementation("androidx.test:runner:1.7.0")
    androidTestImplementation("androidx.test.ext:junit:1.3.0")
    testImplementation("junit:junit:4.13.2")
    testImplementation("com.squareup.okhttp3:mockwebserver:4.12.0")
    testImplementation("org.jetbrains.kotlinx:kotlinx-coroutines-test:1.9.0")
}
