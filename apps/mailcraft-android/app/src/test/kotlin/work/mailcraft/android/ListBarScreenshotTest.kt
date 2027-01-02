// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
package work.mailcraft.android

import androidx.compose.runtime.Composable
import androidx.compose.ui.platform.ComposeView
import app.cash.paparazzi.DeviceConfig
import app.cash.paparazzi.Paparazzi
import com.android.ide.common.rendering.api.SessionParams
import com.android.resources.NightMode.NIGHT
import com.android.resources.NightMode.NOTNIGHT
import org.junit.Rule
import org.junit.Test

/** The list's "message deleted" bar with its Undo, above the Compose and Drafts buttons (not under them). */
private const val BAR_SHOWN_MS = 1_000L
private const val FRAMES_PER_SECOND = 4

class ListBarScreenshotTest {
    @get:Rule
    val paparazzi = Paparazzi(
        deviceConfig = DeviceConfig.PIXEL_5,
        renderingMode = SessionParams.RenderingMode.NORMAL,
        maxPercentDifference = TOLERANCE,
    )

    private fun shoot(name: String, night: Boolean, fontScale: Float) {
        paparazzi.unsafeUpdateConfig(
            DeviceConfig.PIXEL_5.copy(nightMode = if (night) NIGHT else NOTNIGHT, fontScale = fontScale),
        )
        // The bar animates in: the frame a second on (recorded as a short film, one frame of which is looked at).
        val view = ComposeView(paparazzi.context).apply { setContent { Bar() } }
        paparazzi.gif(view, name, 0L, BAR_SHOWN_MS, FRAMES_PER_SECOND)
    }

    @Composable
    private fun Bar() {
        val notice = NoticeEvent(1, ListNotice.Done(Triage.Delete, 1, command = 1))
        ShellShots.Shell(with = ShellShots.data.withMail(ShellShots.listUi().copy(notice = notice)))
    }

    @Test
    fun barLight100() = shoot("list_bar_light_100", false, 1f)

    @Test
    fun barDark100() = shoot("list_bar_dark_100", true, 1f)

    @Test
    fun barLight200() = shoot("list_bar_light_200", false, 2f)
}
