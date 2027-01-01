// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
package work.mailcraft.android

import app.cash.paparazzi.DeviceConfig
import app.cash.paparazzi.Paparazzi
import com.android.resources.NightMode
import org.junit.Rule
import org.junit.Test

/** What a long press on a link offers, and the list of every link a screen reader is given. */
class LinkMenuScreenshotTest {
    @get:Rule
    val paparazzi = Paparazzi(deviceConfig = DeviceConfig.PIXEL_6, maxPercentDifference = 0.05)

    private fun shoot(night: Boolean, scale: Float) {
        paparazzi.unsafeUpdateConfig(
            DeviceConfig.PIXEL_6.copy(
                nightMode = if (night) NightMode.NIGHT else NightMode.NOTNIGHT,
                fontScale = scale,
            ),
        )
        val suffix = "${if (night) "dark" else "light"}_${(scale * 100).toInt()}"
        paparazzi.snapshot("link_menu_$suffix") {
            ShellShots.Fixed {
                LinkDetails(
                    EnglishTexts,
                    LinkInfo(
                        LinkGoes.Browser,
                        "https://shop.example/offer?id=7",
                        "https://shop.example/offer?id=7&utm_source=letter&fbclid=abc",
                    ),
                    {},
                ) {}
            }
        }
    }

    private fun list(night: Boolean) {
        val mode = if (night) NightMode.NIGHT else NightMode.NOTNIGHT
        paparazzi.unsafeUpdateConfig(DeviceConfig.PIXEL_6.copy(nightMode = mode))
        paparazzi.snapshot("link_list_${if (night) "dark" else "light"}") {
            ShellShots.Fixed {
                val links = (1..40).map { LinkInfo(LinkGoes.Browser, "https://shop.example/offer/$it") }
                LinkList(EnglishTexts, links, {}) {}
            }
        }
    }

    @Test
    fun withoutCodes() {
        paparazzi.snapshot("link_menu_plain_light") {
            ShellShots.Fixed {
                val link = LinkInfo(LinkGoes.Browser, "https://shop.example/offer?id=7")
                LinkDetails(EnglishTexts, link, {}) {}
            }
        }
    }

    @Test
    fun listLight() = list(night = false)

    @Test
    fun listDark() = list(night = true)

    @Test
    fun light() = shoot(night = false, scale = 1f)

    @Test
    fun dark() = shoot(night = true, scale = 1f)

    @Test
    fun lightLarge() = shoot(night = false, scale = 2f)

    @Test
    fun darkLarge() = shoot(night = true, scale = 2f)
}
