package xyz.n631023.yutty.benchmark

import androidx.benchmark.macro.MacrobenchmarkScope
import androidx.test.uiautomator.By
import androidx.test.uiautomator.Until

const val PACKAGE = "xyz.n631023.yutty"
private const val TIMEOUT = 5_000L

/** Waits for the host list, the first screen. */
fun MacrobenchmarkScope.awaitHosts() {
    device.wait(Until.hasObject(By.text("Hosts")), TIMEOUT)
}

/** Host list → new-host form, settings and sync, keychain, forwarding, back each time. */
fun MacrobenchmarkScope.browse() {
    device.findObject(By.text("Add host"))?.click()
    device.wait(Until.hasObject(By.text("New host")), TIMEOUT)
    device.pressBack()
    awaitHosts()
    device.findObject(By.desc("Settings"))?.click()
    device.wait(Until.hasObject(By.text("Diagnostics")), TIMEOUT)
    device.findObject(By.text("Sync with the desktop"))?.click()
    device.wait(Until.hasObject(By.text("Store")), TIMEOUT)
    device.pressBack()
    device.wait(Until.hasObject(By.text("Diagnostics")), TIMEOUT)
    device.pressBack()
    awaitHosts()
    for (screen in listOf("Keychain", "Port forwarding")) {
        device.findObject(By.desc(screen))?.click()
        device.waitForIdle()
        device.pressBack()
        awaitHosts()
    }
}

/** Settings → Diagnostics → Terminal demo, ready to flood. */
fun MacrobenchmarkScope.openTerminalDemo() {
    device.findObject(By.desc("Settings"))?.click()
    device.wait(Until.hasObject(By.text("Diagnostics")), TIMEOUT)
    device.findObject(By.text("Diagnostics"))?.click()
    device.wait(Until.hasObject(By.text("Terminal demo")), TIMEOUT)
    device.findObject(By.text("Terminal demo"))?.click()
    device.wait(Until.hasObject(By.text("Flood")), TIMEOUT)
}

/** Starts the local flood and waits until the button is enabled again. */
fun MacrobenchmarkScope.flood() {
    device.findObject(By.text("Flood"))?.click()
    device.wait(Until.hasObject(By.text("Flood").enabled(false)), TIMEOUT)
    device.wait(Until.hasObject(By.text("Flood").enabled(true)), 60_000L)
}
