import com.android.build.api.artifact.SingleArtifact
import java.util.Properties
import org.gradle.api.DefaultTask
import org.gradle.api.GradleException
import org.gradle.api.file.RegularFileProperty
import org.gradle.api.tasks.InputFile
import org.gradle.api.tasks.OutputFile
import org.gradle.api.tasks.TaskAction
import org.jetbrains.kotlin.gradle.dsl.JvmTarget

plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.android)
    alias(libs.plugins.kotlin.compose)
}

abstract class VerifyNoNetworkPermissionTask : DefaultTask() {
    @get:InputFile
    abstract val mergedManifest: RegularFileProperty

    @get:OutputFile
    abstract val reportFile: RegularFileProperty

    @TaskAction
    fun verify() {
        val manifestFile = mergedManifest.get().asFile
        val xml = manifestFile.readText(Charsets.UTF_8)
        val forbidden = listOf(
            "android.permission.INTERNET",
            "android.permission.ACCESS_NETWORK_STATE",
        )
        val hits = forbidden.filter { xml.contains(it) }
        val usesPermissions = Regex("""<uses-permission\b[^>]*>""")
            .findAll(xml)
            .map { it.value.trim() }
            .toList()

        val outFile = reportFile.get().asFile
        outFile.parentFile?.mkdirs()
        outFile.writeText(
            buildString {
                appendLine("manifest=${manifestFile.absolutePath}")
                appendLine("forbiddenHits=${hits.size}")
                appendLine("usesPermissionCount=${usesPermissions.size}")
                usesPermissions.forEach { appendLine("  $it") }
            },
        )

        if (hits.isNotEmpty()) {
            throw GradleException(
                "Forbidden network permission(s) found in merged manifest: ${hits.joinToString()}",
            )
        }
        logger.lifecycle("VerifyNoNetworkPermission OK (${outFile.name}, usesPermissions=${usesPermissions.size})")
    }
}

android {
    namespace = "com.abacus.app"
    compileSdk = 35

    defaultConfig {
        applicationId = "com.abacus.app"
        minSdk = 26
        targetSdk = 35
        versionCode = 1
        versionName = "1.0.0"
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"

        ndk {
            abiFilters += "arm64-v8a"
        }
    }

    buildFeatures {
        compose = true
    }

    dependenciesInfo {
        includeInApk = false
        includeInBundle = false
    }

    packaging {
        resources {
            excludes += "/META-INF/{AL2.0,LGPL2.1}"
            excludes += "/META-INF/*.version"
            excludes += "/kotlin/**"
            excludes += "/DebugProbesKt.bin"
        }
    }

    signingConfigs {
        val propsFile = rootProject.file("keystore.properties")
        val props = Properties()
        if (propsFile.isFile) {
            propsFile.inputStream().use { props.load(it) }
        }
        val storePath = props.getProperty("storeFile") ?: System.getenv("ABACUS_RELEASE_STORE_FILE")
        val storePass = props.getProperty("storePassword") ?: System.getenv("ABACUS_RELEASE_STORE_PASSWORD")
        val alias = props.getProperty("keyAlias") ?: System.getenv("ABACUS_RELEASE_KEY_ALIAS")
        val keyPass = props.getProperty("keyPassword") ?: System.getenv("ABACUS_RELEASE_KEY_PASSWORD")
        if (!storePath.isNullOrBlank() && !storePass.isNullOrBlank() && !alias.isNullOrBlank() && !keyPass.isNullOrBlank()) {
            create("release") {
                storeFile = rootProject.file(storePath)
                storePassword = storePass
                keyAlias = alias
                keyPassword = keyPass
            }
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(
                getDefaultProguardFile("proguard-android-optimize.txt"),
                "proguard-rules.pro",
            )
            signingConfig = signingConfigs.findByName("release") ?: signingConfigs.getByName("debug")
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

kotlin {
    compilerOptions {
        jvmTarget.set(JvmTarget.JVM_17)
    }
}

androidComponents {
    onVariants { variant ->
        val capName = variant.name.replaceFirstChar { it.uppercaseChar() }
        val verifyTask = tasks.register<VerifyNoNetworkPermissionTask>(
            "verify${capName}NoNetworkPermission",
        ) {
            group = "verification"
            description = "Verify ${variant.name} merged manifest has no network permissions"
            mergedManifest.set(variant.artifacts.get(SingleArtifact.MERGED_MANIFEST))
            reportFile.set(
                layout.buildDirectory.file("reports/p0/${variant.name}-manifest-permissions.txt"),
            )
        }
        tasks.matching { it.name == "assemble$capName" }.configureEach {
            dependsOn(verifyTask)
        }
        tasks.matching { it.name == "check" }.configureEach {
            dependsOn(verifyTask)
        }
    }
}

dependencies {
    implementation(project(":core"))
    implementation(project(":data"))

    implementation(platform(libs.androidx.compose.bom))
    implementation(libs.androidx.compose.ui)
    implementation(libs.androidx.compose.foundation)
    implementation(libs.androidx.compose.material3)
    implementation(libs.androidx.activity.compose)

    debugImplementation(libs.androidx.compose.ui.test.manifest)

    testImplementation(libs.junit)

    androidTestImplementation(platform(libs.androidx.compose.bom))
    androidTestImplementation(libs.androidx.compose.ui.test.junit4)
    androidTestImplementation(libs.androidx.test.ext.junit)
    androidTestImplementation(libs.androidx.test.runner)
    androidTestImplementation(libs.junit)
}
