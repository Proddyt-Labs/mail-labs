// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
@file:Suppress("MaxLineLength")

package work.mailcraft.android

import android.view.MotionEvent
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material3.Surface
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import app.cash.paparazzi.DeviceConfig
import app.cash.paparazzi.Paparazzi
import com.android.ide.common.rendering.api.SessionParams
import com.android.resources.NightMode
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertFalse
import org.junit.Rule
import org.junit.Test
import uniffi.mailcraft_mobile.ComposeFile
import uniffi.mailcraft_mobile.ComposeParagraph
import uniffi.mailcraft_mobile.ComposeSpan
import uniffi.mailcraft_mobile.ListMark
import uniffi.mailcraft_mobile.RecipientLine

private const val SCROLLED = 900
private val PhoneTall = DeviceConfig.PIXEL_5.copy(screenHeight = 2_400)

/** The composer as another app's share leaves it: invented files and text, `example.org` only. */
internal object ShareShots {
    private const val LINK = "https://example.org/garden/north-bed"
    private const val BODY = "Worth a look\n$LINK"

    private fun ui(files: List<ComposeFile>, text: String = BODY, subject: String = "North bed", skipped: String? = null): ComposeUi {
        val link = text.indexOf(LINK)
        val spans = if (link >= 0) listOf(ComposeSpan(link.toUInt(), (link + LINK.length).toUInt(), bold = false, italic = false, underline = true, link = LINK)) else emptyList()
        val paragraphs = if (text.isEmpty()) emptyList() else listOf(ComposeParagraph(0u, text.length.toUInt(), ListMark.NONE, 0u.toUByte(), 0u, false))
        val view = composeView(text = text, subject = subject, files = files, spans = spans, paragraphs = paragraphs, signature = "", dirty = true)
        return ComposeUi(
            view = view,
            body = TextFieldValue(text, TextRange(text.length)),
            subject = subject,
            people = mapOf(RecipientLine.TO to emptyList(), RecipientLine.CC to emptyList(), RecipientLine.BCC to emptyList()),
            accounts = Cast.accounts,
            skipped = skipped,
            edits = 1,
        )
    }

    fun oneFile() = ui(listOf(ComposeFile(0u, "Planting plan for the north bed.pdf", "application/pdf", 1_240_000uL)))

    /** More than the screen holds. */
    fun long() = ui(emptyList(), text = (1..80).joinToString("\n") { "Row $it: beans" })

    fun severalFiles() = ui(
        listOf(
            ComposeFile(0u, "IMG_0412.jpg", "image/jpeg", 3_200_000uL),
            ComposeFile(1u, "IMG_0413.jpg", "image/jpeg", 2_900_000uL),
            ComposeFile(2u, "Soil notes.txt", "text/plain", 2_400uL),
            ComposeFile(3u, "picture.png", "image/png", 480_000uL),
        ),
        text = "",
        subject = "",
    )

    /** Nothing could be attached: the composer opens empty and says why, in the words the app uses. */
    fun refused(): ComposeUi {
        val why = refusalText(
            EnglishTexts,
            listOf(Refusal(Why.TooLarge, "disk-image.iso"), Refusal(Why.Unreadable), Refusal(Why.TooMany, count = 3)),
        )
        return ui(emptyList(), text = "", subject = "", skipped = why)
    }
}

@Composable
private fun Screen(ui: ComposeUi, scroll: ScrollState = rememberScrollState()) {
    CompositionLocalProvider(LocalDecodeInPlace provides true) {
        MailCraftTheme { Surface { ComposerScreen(EnglishTexts, ui, ComposerActions.None, ComposerPickers.None, scroll = scroll) } }
    }
}

/** The composer opened from a share: one file with a link, several files, and a share that was refused. */
class ComposerShareScreenshotTest {
    @get:Rule
    val paparazzi = Paparazzi(deviceConfig = PhoneTall, renderingMode = SessionParams.RenderingMode.NORMAL, maxPercentDifference = TOLERANCE)

    private val looks = listOf(Triple("light_100", false, 1f), Triple("dark_200", true, 2f))

    private fun shoot(name: String, ui: ComposeUi, looks: List<Triple<String, Boolean, Float>> = this.looks, screen: @Composable () -> Unit = { Screen(ui) }) {
        for ((suffix, night, scale) in looks) {
            paparazzi.unsafeUpdateConfig(PhoneTall.copy(nightMode = if (night) NightMode.NIGHT else NightMode.NOTNIGHT, fontScale = scale))
            paparazzi.snapshot("composer_share_${name}_phone_$suffix") {
                screen()
            }
        }
    }

    @Test
    fun oneFile() = shoot("one_file", ShareShots.oneFile())

    @Test
    fun severalFiles() = shoot("several_files", ShareShots.severalFiles())

    /** Another app shows over it: Send is off, and the line that says why is above what is scrolled. */
    @Test
    fun waiting() {
        // (Seen, until the screen says that its window isn't in focus: none is here.)
        val guard = OutsideYes().apply {
            runBlocking { focused(true) {} }
            written()
            touched(down = true, MotionEvent.FLAG_WINDOW_IS_OBSCURED)
        }
        val ui = ShareShots.long().copy(guard = guard)
        shoot("waiting", ui, looks + listOf(Triple("dark_100", true, 1f), Triple("light_200", false, 2f))) {
            Screen(ui, rememberScrollState(SCROLLED))
        }
        assertFalse("the screen watches the focus", guard.seen)
    }

    @Test
    fun refused() = shoot("refused", ShareShots.refused())
}
