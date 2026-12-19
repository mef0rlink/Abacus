import org.gradle.api.artifacts.component.ModuleComponentIdentifier
import org.jetbrains.kotlin.gradle.dsl.JvmTarget

plugins {
    alias(libs.plugins.kotlin.jvm)
    alias(libs.plugins.kotlin.serialization)
}

java {
    sourceCompatibility = JavaVersion.VERSION_17
    targetCompatibility = JavaVersion.VERSION_17
}

kotlin {
    compilerOptions {
        jvmTarget.set(JvmTarget.JVM_17)
    }
}

dependencies {
    implementation(libs.kotlinx.serialization.json)
    implementation(libs.kotlinx.coroutines.core)
    testImplementation(libs.junit)
}

val verifyCoreIsolation by tasks.registering {
    group = "verification"
    description = "Verify :core has zero Android, SQLCipher, or SQL imports/dependencies"
    doLast {
        val forbiddenImportRegex = Regex("""^\s*import\s+(android\.|androidx\.|net\.zetetic\.|java\.sql\.|javax\.sql\.)""")
        val sourceRoots = listOf(file("src/main"), file("src/test")).filter { it.exists() }
        val ktFiles = sourceRoots.flatMap { root ->
            root.walkTopDown().filter { it.isFile && it.extension == "kt" }.toList()
        }

        val sourceViolations = mutableListOf<String>()
        ktFiles.forEach { file ->
            file.readLines().forEachIndexed { idx, line ->
                if (forbiddenImportRegex.containsMatchIn(line)) {
                    sourceViolations += "${file.relativeTo(projectDir)}:${idx + 1}: ${line.trim()}"
                }
            }
        }

        val runtimeComponents = configurations.getByName("runtimeClasspath")
            .incoming
            .resolutionResult
            .allComponents
            .mapNotNull { component ->
                val id = component.id
                if (id is ModuleComponentIdentifier) "${id.group}:${id.module}:${id.version}" else null
            }
            .distinct()
            .sorted()

        val depViolations = runtimeComponents.filter { coord ->
            val group = coord.substringBefore(':')
            group.startsWith("androidx") || group.startsWith("com.android") || group == "net.zetetic"
        }

        if (sourceViolations.isNotEmpty() || depViolations.isNotEmpty()) {
            val details = buildString {
                if (sourceViolations.isNotEmpty()) {
                    appendLine("Forbidden imports in :core:")
                    sourceViolations.forEach { appendLine("  - $it") }
                }
                if (depViolations.isNotEmpty()) {
                    appendLine("Forbidden runtime dependencies in :core:")
                    depViolations.forEach { appendLine("  - $it") }
                }
            }
            throw GradleException(details.trim())
        }

        logger.lifecycle(
            "verifyCoreIsolation OK: ${ktFiles.size} files scanned, ${runtimeComponents.size} runtime components"
        )
    }
}

tasks.test {
    systemProperty("abacus.fixtureFile", rootProject.file("fixtures/p0-fixture.json").absolutePath)
    dependsOn(verifyCoreIsolation)
}

tasks.named("check") {
    dependsOn(verifyCoreIsolation)
}
