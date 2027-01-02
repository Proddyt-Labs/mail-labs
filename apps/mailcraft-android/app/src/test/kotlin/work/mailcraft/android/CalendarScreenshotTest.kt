// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
@file:Suppress("MaxLineLength")

package work.mailcraft.android

import android.view.MotionEvent
import app.cash.paparazzi.DeviceConfig
import app.cash.paparazzi.Paparazzi
import com.android.ide.common.rendering.api.SessionParams
import com.android.resources.NightMode
import java.time.LocalDate
import kotlinx.coroutines.runBlocking
import org.junit.Rule
import org.junit.Test

private val NOV_4: LocalDate = CalendarShots.today

/** The Calendar tab on a phone: its four views, an invitation and the editor, light and dark, 100% and 200%. */
class PhoneCalendarScreenshotTest {
    @get:Rule
    val paparazzi = Paparazzi(
        deviceConfig = DeviceConfig.PIXEL_5,
        renderingMode = SessionParams.RenderingMode.NORMAL,
        maxPercentDifference = TOLERANCE,
    )

    private fun shoot(name: String, night: Boolean, fontScale: Float, state: CalendarUiState) {
        paparazzi.unsafeUpdateConfig(
            DeviceConfig.PIXEL_5.copy(nightMode = if (night) NightMode.NIGHT else NightMode.NOTNIGHT, fontScale = fontScale),
        )
        paparazzi.snapshot(name) { CalendarShots.Shell(state) }
    }

    @Test
    fun agendaLight100() = shoot("calendar_phone_agenda_light_100", false, 1f, CalendarShots.state(CalendarMode.Agenda))

    @Test
    fun agendaDark200() = shoot("calendar_phone_agenda_dark_200", true, 2f, CalendarShots.state(CalendarMode.Agenda))

    @Test
    fun dayLight100() = shoot("calendar_phone_day_light_100", false, 1f, CalendarShots.state(CalendarMode.Day))

    @Test
    fun dayDark200() = shoot("calendar_phone_day_dark_200", true, 2f, CalendarShots.state(CalendarMode.Day))

    @Test
    fun weekLight100() = shoot("calendar_phone_week_light_100", false, 1f, CalendarShots.week())

    @Test
    fun weekDark100() = shoot("calendar_phone_week_dark_100", true, 1f, CalendarShots.week())

    @Test
    fun weekLight200() = shoot("calendar_phone_week_light_200", false, 2f, CalendarShots.week())

    @Test
    fun weekDark200() = shoot("calendar_phone_week_dark_200", true, 2f, CalendarShots.week())

    @Test
    fun monthLight100() = shoot("calendar_phone_month_light_100", false, 1f, CalendarShots.state(CalendarMode.Month))

    @Test
    fun monthDark200() = shoot("calendar_phone_month_dark_200", true, 2f, CalendarShots.state(CalendarMode.Month))

    @Test
    fun invitationLight100() = shoot(
        "calendar_phone_invitation_light_100",
        false,
        1f,
        CalendarShots.state(CalendarMode.Agenda, page = CalendarPage.Detail(CalendarShots.detail, NOV_4)),
    )

    @Test
    fun invitationDark200() = shoot(
        "calendar_phone_invitation_dark_200",
        true,
        2f,
        CalendarShots.state(CalendarMode.Agenda, page = CalendarPage.Detail(CalendarShots.detail, NOV_4)),
    )

    @Test
    fun editorLight100() = shoot(
        "calendar_phone_editor_light_100",
        false,
        1f,
        CalendarShots.state(CalendarMode.Agenda, page = CalendarPage.Editor(CalendarShots.draft)),
    )

    @Test
    fun editorDark200() = shoot(
        "calendar_phone_editor_dark_200",
        true,
        2f,
        CalendarShots.state(CalendarMode.Agenda, page = CalendarPage.Editor(CalendarShots.draft)),
    )

    /** A calendar file another app handed over: the question before any of it is added. */
    private fun importing() = CalendarShots.state(CalendarMode.Agenda)
        .copy(ask = Ask.Import(IcsLook.Holds("Garden club 2027.ics", events = 12, tasks = 1, replaced = 2), ByteArray(0)))

    @Test
    fun importLight100() = shoot("calendar_phone_import_light_100", false, 1f, importing())

    @Test
    fun importDark200() = shoot("calendar_phone_import_dark_200", true, 2f, importing())

    /** The same form once it takes a yes, and after a touch through another app's window. */
    @Test
    fun importCovered() {
        val guard = OutsideYes()
        runBlocking { guard.focused(true) {} }
        guard.touched(down = true, MotionEvent.FLAG_WINDOW_IS_OBSCURED)
        paparazzi.snapshot("calendar_phone_import_covered") {
            MailCraftTheme(false) { OutsideQuestion(EnglishTexts, "Import Calendar File", "Import", {}, {}, guard) {} }
        }
    }
}

/** The same on a tablet. */
class TabletCalendarScreenshotTest {
    @get:Rule
    val paparazzi = Paparazzi(
        deviceConfig = DeviceConfig.NEXUS_10,
        renderingMode = SessionParams.RenderingMode.NORMAL,
        maxPercentDifference = TOLERANCE,
    )

    private fun shoot(name: String, night: Boolean, fontScale: Float, state: CalendarUiState) {
        paparazzi.unsafeUpdateConfig(
            DeviceConfig.NEXUS_10.copy(nightMode = if (night) NightMode.NIGHT else NightMode.NOTNIGHT, fontScale = fontScale),
        )
        paparazzi.snapshot(name) { CalendarShots.Shell(state) }
    }

    @Test
    fun agendaLight100() = shoot("calendar_tablet_agenda_light_100", false, 1f, CalendarShots.state(CalendarMode.Agenda))

    @Test
    fun dayDark100() = shoot("calendar_tablet_day_dark_100", true, 1f, CalendarShots.state(CalendarMode.Day))

    @Test
    fun weekLight100() = shoot("calendar_tablet_week_light_100", false, 1f, CalendarShots.week())

    @Test
    fun weekDark200() = shoot("calendar_tablet_week_dark_200", true, 2f, CalendarShots.week())

    @Test
    fun monthLight200() = shoot("calendar_tablet_month_light_200", false, 2f, CalendarShots.state(CalendarMode.Month))

    @Test
    fun editorDark100() = shoot(
        "calendar_tablet_editor_dark_100",
        true,
        1f,
        CalendarShots.state(CalendarMode.Agenda, page = CalendarPage.Editor(CalendarShots.draft)),
    )
}
