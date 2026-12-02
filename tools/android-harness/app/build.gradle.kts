import java.util.Properties
import org.gradle.api.tasks.testing.Test

plugins {
    id("com.android.application")
}

val staging = Properties()
val stagingFile = rootProject.file("staged.properties")
if (stagingFile.isFile) stagingFile.inputStream().use { staging.load(it) }
val stagedAbi = staging.getProperty("abi")

fun signingValue(name: String): String? = providers.gradleProperty(name)
    .orElse(providers.environmentVariable(name)).orNull
val localKeystore = signingValue("HARNESS_KEYSTORE")

android {
    namespace = "dev.vstaudio.harness"
    compileSdk = 36
    buildToolsVersion = "36.0.0"
    defaultConfig {
        applicationId = "dev.vstaudio.harness"
        minSdk = 30
        targetSdk = 36
        versionCode = 1
        versionName = "0.1"
        if (stagedAbi != null) ndk { abiFilters += stagedAbi }
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    buildFeatures { aidl = false }
    if (localKeystore != null) {
        signingConfigs {
            create("localDebug") {
                storeFile = file(localKeystore)
                storePassword = signingValue("HARNESS_STORE_PASSWORD")
                    ?: error("HARNESS_STORE_PASSWORD is required with HARNESS_KEYSTORE")
                keyAlias = signingValue("HARNESS_KEY_ALIAS") ?: "androiddebugkey"
                keyPassword = signingValue("HARNESS_KEY_PASSWORD")
                    ?: error("HARNESS_KEY_PASSWORD is required with HARNESS_KEYSTORE")
            }
        }
        buildTypes { debug { signingConfig = signingConfigs.getByName("localDebug") } }
    }
    packaging {
        jniLibs {
            useLegacyPackaging = true
            // These include PIE executables disguised as libraries for APK extraction.
            keepDebugSymbols += "**/*.so"
        }
    }
}

androidComponents {
    beforeVariants(selector().all()) { variant ->
        variant.enable = variant.buildType == "debug"
    }
}

val verifyStaged by tasks.registering {
    doLast {
        check(stagingFile.isFile && stagedAbi in setOf("arm64-v8a", "x86_64")) {
            "No Android payload staged. Run python3 stage.py --target <aarch64-linux-android|x86_64-linux-android> with CARGO_TARGET_DIR first."
        }
        val assets = file("src/main/assets")
        val native = file("src/main/jniLibs/$stagedAbi")
        check(assets.resolve("plan.json").isFile && native.resolve("libvst_audio_worker.so").isFile &&
            assets.resolve("fixtures/Matrix.vst3").isDirectory &&
            assets.resolve("fixtures/Advanced.vst3").isDirectory) {
            "Incomplete Android payload. Run stage.py again before building."
        }
        if (staging.getProperty("glibc") == "true") {
            check(native.resolve("libvst_rtld.so").isFile && listOf(
                "worker", "lib/libc.so.6", "lib/libgcc_s.so.1",
                "Matrix.vst3/Contents/aarch64-linux/Matrix.so",
                "Advanced.vst3/Contents/aarch64-linux/Advanced.so",
            ).all { assets.resolve("glibc/$it").isFile }) {
                "Incomplete glibc payload. Run stage.py --glibc <directory> again."
            }
        }
    }
}
tasks.named("preBuild") { dependsOn(verifyStaged) }

// Plain JVM checks, with no JUnit/JSON/test-framework dependencies. Reuse AGP's
// test compilation and classpath, then run the assertion-based test main.
val checkHarnessJvm by tasks.registering(JavaExec::class) {
    dependsOn("compileDebugUnitTestSources")
    mainClass.set("dev.vstaudio.harness.HarnessTestsKt")
    val testTmp = layout.buildDirectory.dir("jvm-test-tmp")
    systemProperty("harness.testTmp", testTmp.get().asFile.absolutePath)
    systemProperty("harness.planFile", file("src/main/assets/plan.json").absolutePath)
    doFirst { testTmp.get().asFile.mkdirs() }
    classpath = files(provider { tasks.named<Test>("testDebugUnitTest").get().classpath })
}
tasks.withType<Test>().configureEach {
    failOnNoDiscoveredTests = false
    dependsOn(checkHarnessJvm)
}
