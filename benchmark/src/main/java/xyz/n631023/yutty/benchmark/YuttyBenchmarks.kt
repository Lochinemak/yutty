package xyz.n631023.yutty.benchmark

import androidx.benchmark.macro.BaselineProfileMode
import androidx.benchmark.macro.CompilationMode
import androidx.benchmark.macro.FrameTimingMetric
import androidx.benchmark.macro.StartupMode
import androidx.benchmark.macro.StartupTimingMetric
import androidx.benchmark.macro.junit4.MacrobenchmarkRule
import androidx.test.ext.junit.runners.AndroidJUnit4
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

/**
 * Startup, navigation and terminal-flood frame timing, each without and with
 * the Baseline Profile:
 *   ./gradlew :benchmark:connectedBenchmarkReleaseAndroidTest
 */
@RunWith(AndroidJUnit4::class)
class YuttyBenchmarks {
    @get:Rule
    val rule = MacrobenchmarkRule()

    private val none = CompilationMode.None()
    private val profile = CompilationMode.Partial(BaselineProfileMode.Require)

    @Test fun startupNoProfile() = startup(none)
    @Test fun startupWithProfile() = startup(profile)
    @Test fun browseWithProfile() = browse(profile)
    @Test fun floodNoProfile() = flood(none)
    @Test fun floodWithProfile() = flood(profile)

    private fun startup(mode: CompilationMode) = rule.measureRepeated(
        packageName = PACKAGE,
        metrics = listOf(StartupTimingMetric()),
        compilationMode = mode,
        startupMode = StartupMode.COLD,
        iterations = 10,
        setupBlock = { pressHome() },
    ) {
        startActivityAndWait()
        awaitHosts()
    }

    private fun browse(mode: CompilationMode) = rule.measureRepeated(
        packageName = PACKAGE,
        metrics = listOf(FrameTimingMetric()),
        compilationMode = mode,
        startupMode = StartupMode.WARM,
        iterations = 5,
        setupBlock = {
            pressHome()
            startActivityAndWait()
            awaitHosts()
        },
    ) {
        browse()
    }

    private fun flood(mode: CompilationMode) = rule.measureRepeated(
        packageName = PACKAGE,
        metrics = listOf(FrameTimingMetric()),
        compilationMode = mode,
        startupMode = StartupMode.WARM,
        iterations = 3,
        setupBlock = {
            pressHome()
            startActivityAndWait()
            awaitHosts()
            openTerminalDemo()
        },
    ) {
        flood()
    }
}
