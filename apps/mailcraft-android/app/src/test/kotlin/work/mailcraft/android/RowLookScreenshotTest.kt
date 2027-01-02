// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
package work.mailcraft.android

import androidx.compose.foundation.layout.Column
import androidx.compose.runtime.Composable
import app.cash.paparazzi.DeviceConfig
import app.cash.paparazzi.Paparazzi
import com.android.ide.common.rendering.api.SessionParams
import com.android.resources.NightMode.NIGHT
import com.android.resources.NightMode.NOTNIGHT
import org.junit.Rule
import org.junit.Test

/** Unread, read, flagged unread and flagged read rows, light and dark (#3400). */
class RowLookScreenshotTest {
    @get:Rule
    val paparazzi = Paparazzi(
        deviceConfig = DeviceConfig.PIXEL_5,
        renderingMode = SessionParams.RenderingMode.SHRINK,
        maxPercentDifference = TOLERANCE,
    )

    private fun shoot(name: String, night: Boolean) {
        paparazzi.unsafeUpdateConfig(DeviceConfig.PIXEL_5.copy(nightMode = if (night) NIGHT else NOTNIGHT))
        paparazzi.snapshot(name) { Rows() }
    }

    @Composable
    private fun Rows() {
        val base = ShellShots.rows[3]
        ShellShots.Fixed {
            Column {
                val look = listOf(
                    base.copy(id = 1u, sender = "Ada Example (unread)", unread = true),
                    base.copy(id = 2u, sender = "Bo Example (read)", unread = false),
                    base.copy(id = 3u, sender = "Cy Example (flagged, unread)", unread = true, flagged = true),
                    base.copy(id = 4u, sender = "Di Example (flagged, read)", unread = false, flagged = true),
                )
                look.forEach { MailRowContent(EnglishTexts, it, SwipeConfig(), RowActions({}, {})) }
            }
        }
    }

    @Test
    fun rowsLight() = shoot("row_look_light", false)

    @Test
    fun rowsDark() = shoot("row_look_dark", true)
}
