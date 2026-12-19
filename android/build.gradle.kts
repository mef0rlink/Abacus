import org.gradle.api.artifacts.component.ModuleComponentIdentifier
import org.gradle.api.tasks.testing.logging.TestExceptionFormat

plugins {
    alias(libs.plugins.android.application) apply false
    alias(libs.plugins.android.library) apply false
    alias(libs.plugins.kotlin.android) apply false
    alias(libs.plugins.kotlin.jvm) apply false
    alias(libs.plugins.kotlin.compose) apply false
    alias(libs.plugins.kotlin.serialization) apply false
}

val forbiddenDependencyPrefixes = listOf(
    "androidx.room:",
    "com.google.dagger:",
    "io.insert-koin:",
    "com.google.code.gson:",
    "androidx.work:",
    "androidx.glance:",
    "androidx.compose.material:material-icons-extended",
    "androidx.navigation:",
    "androidx.appcompat:",
    "androidx.fragment:",
    "androidx.constraintlayout:",
    "com.google.android.material:",
    "com.squareup.okhttp3:",
    "com.squareup.retrofit2:",
    "io.ktor:",
    "com.github.PhilJay:",
    "com.patrykandpatrick.vico:",
)

subprojects {
    tasks.withType<Test>().configureEach {
        testLogging {
            events("passed", "failed", "skipped")
            exceptionFormat = TestExceptionFormat.FULL
        }
    }

    tasks.register("verifyDependencyWhitelist") {
        group = "verification"
        description = "Verify runtime dependencies comply with the Abacus lightweight whitelist"
        doLast {
            val targetConfigNames = setOf(
                "runtimeClasspath",
                "debugRuntimeClasspath",
                "releaseRuntimeClasspath",
            )
            val reportDir = layout.buildDirectory.dir("reports/p0").get().asFile
            reportDir.mkdirs()

            val violations = mutableListOf<String>()
            var checkedConfigs = 0

            configurations
                .filter { it.name in targetConfigNames && it.isCanBeResolved }
                .sortedBy { it.name }
                .forEach { config ->
                    checkedConfigs++
                    val modules = config.incoming.resolutionResult.allComponents
                        .mapNotNull { component ->
                            val id = component.id
                            if (id is ModuleComponentIdentifier) {
                                "${id.group}:${id.module}:${id.version}"
                            } else {
                                null
                            }
                        }
                        .distinct()
                        .sorted()

                    modules.forEach { coord ->
                        val matchedPrefix = forbiddenDependencyPrefixes.firstOrNull { prefix ->
                            coord.startsWith(prefix)
                        }
                        if (matchedPrefix != null) {
                            violations += "${project.path} [${config.name}] forbidden dependency '$coord' (matched '$matchedPrefix')"
                        }
                    }

                    val reportFile = reportDir.resolve("dependencies-${config.name}.txt")
                    reportFile.writeText(modules.joinToString(separator = "\n", postfix = "\n"))
                }

            if (violations.isNotEmpty()) {
                throw GradleException("Dependency whitelist violations:\n" + violations.joinToString("\n"))
            }
            logger.lifecycle("verifyDependencyWhitelist OK (${project.path}, $checkedConfigs configurations checked)")
        }
    }
}
