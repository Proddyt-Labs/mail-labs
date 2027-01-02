// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
@file:Suppress("MaxLineLength")

package work.mailcraft.android

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import app.cash.paparazzi.DeviceConfig
import app.cash.paparazzi.Paparazzi
import com.android.ide.common.rendering.api.SessionParams
import com.android.resources.NightMode
import com.android.resources.ScreenOrientation
import org.junit.Rule
import org.junit.Test

/** Add Account's first page and a mail account with a password, with invented people and servers. */
class MailAccountScreenshotTest {
    @get:Rule
    val paparazzi = Paparazzi(
        deviceConfig = DeviceConfig.PIXEL_5,
        renderingMode = SessionParams.RenderingMode.NORMAL,
        maxPercentDifference = TOLERANCE,
    )

    // A long page is drawn on a taller screen, so that the shot holds all of it at twice the text size.
    private fun shoot(name: String, night: Boolean, fontScale: Float, tall: Boolean = false, content: @Composable () -> Unit) {
        val device = DeviceConfig.PIXEL_5
        paparazzi.unsafeUpdateConfig(
            device.copy(
                nightMode = if (night) NightMode.NIGHT else NightMode.NOTNIGHT,
                fontScale = fontScale,
                screenHeight = if (tall) TALL else device.screenHeight,
            ),
        )
        paparazzi.snapshot(name) { content() }
    }

    private val none = AccountActions()
    private val known = SetupForm(
        username = "ada@example.org",
        incoming = ServerForm("imap.example.org", "993", startTls = false),
        outgoing = ServerForm("smtp.example.org", "587", startTls = true),
        service = "Example Mail",
        note = "This provider wants an app password (made in the account's security settings), not the everyday one.",
    )
    private val mail = AccountItem(3u, "Ada Example", "ada@example.org", emptyList(), microsoft = false, passwordSignIn = true)

    @Composable
    private fun Add(state: AddAccountState) = MailCraftTheme {
        Surface(modifier = Modifier.fillMaxSize()) { AddAccountScreen(EnglishTexts, state, none, onBack = {}) }
    }

    private fun form(setup: SetupForm?, password: String = "") =
        AddAccountState.Mail("ada@example.org", "Ada Example", setup, Typed(password))

    @Test
    fun choiceLight100() = shoot("add_account_choice_light_100", false, 1f) { Add(AddAccountState.Choice) }

    @Test
    fun choiceDark200() = shoot("add_account_choice_dark_200", true, 2f) { Add(AddAccountState.Choice) }

    @Test
    fun addressLight100() = shoot("add_mail_address_light_100", false, 1f) { Add(form(null)) }

    @Test
    fun addressDark200() = shoot("add_mail_address_dark_200", true, 2f, tall = true) { Add(form(null)) }

    @Test
    fun passwordLight100() = shoot("add_mail_password_light_100", false, 1f, tall = true) { Add(form(known, "invented")) }

    @Test
    fun passwordDark200() = shoot("add_mail_password_dark_200", true, 2f, tall = true) { Add(form(known, "invented")) }

    @Test
    fun guessedServersDark100() = shoot("add_mail_servers_dark_100", true, 1f, tall = true) {
        Add(form(known.copy(service = "", found = false, note = "")).copy(showServers = true))
    }

    @Test
    fun otherDomainLight200() = shoot("add_mail_other_domain_light_200", false, 2f, tall = true) {
        val hoster = known.incoming.copy(host = "mail.lumen.example", outside = true)
        Add(form(known.copy(service = "", incoming = hoster, outgoing = hoster.copy(port = "465"), note = "")))
    }

    @Test
    fun refusedLight100() = shoot("add_mail_refused_light_100", false, 1f, tall = true) {
        val refused = MailResult.PasswordRefused("sign-in refused: an app password is required")
        Add(form(known, "invented").copy(notice = mailNotice(EnglishTexts, refused)))
    }

    @Test
    fun checkingDark100() = shoot("add_mail_checking_dark_100", true, 1f, tall = true) { Add(form(known, "invented").copy(busy = true)) }

    @Composable
    private fun Again(state: PasswordForm) = MailCraftTheme {
        Surface(modifier = Modifier.fillMaxSize()) {
            Box(modifier = Modifier.padding(24.dp)) { PasswordCard(EnglishTexts, state, none.mail) }
        }
    }

    @Test
    fun passwordAgainLight100() = shoot("password_again_light_100", false, 1f) { Again(PasswordForm(mail)) }

    @Test
    fun passwordAgainDark200() = shoot("password_again_dark_200", true, 2f) {
        Again(PasswordForm(mail, notice = mailNotice(EnglishTexts, MailResult.PasswordRefused(""))))
    }

    @Composable
    private fun Quoted() = MailCraftTheme {
        val ui = AccountsUi(passwordsNeeded = setOf(mail.id), passwordSaid = mapOf(mail.id to "Couldn't check for new mail: sign-in failed: LOGIN failed."))
        Surface(modifier = Modifier.fillMaxSize()) { WithAppNotices(EnglishTexts, ui, listOf(mail), none, {}) {} }
    }

    @Test
    fun passwordNoticeLight100() = shoot("password_notice_light_100", false, 1f) { Quoted() }

    @Test
    fun passwordNoticeDark200() = shoot("password_notice_dark_200", true, 2f, tall = true) { Quoted() }

    // A phone on its side with text at twice its size, and as much as is kept of what a server said.
    @Test
    fun passwordNoticeShortLight200() {
        paparazzi.unsafeUpdateConfig(DeviceConfig.PIXEL_5.copy(screenHeight = 1080, screenWidth = 2340, orientation = ScreenOrientation.LANDSCAPE, fontScale = 2f))
        val said = "Couldn't check for new mail: sign-in failed: LOGIN failed. ".repeat(7).take(400)
        val ui = AccountsUi(passwordsNeeded = setOf(mail.id), passwordSaid = mapOf(mail.id to said))
        paparazzi.snapshot("password_notice_short_light_200") {
            MailCraftTheme {
                Surface(modifier = Modifier.fillMaxSize()) { WithAppNotices(EnglishTexts, ui, listOf(mail), none, {}) { Text("The mail below") } }
            }
        }
    }

    @Composable
    private fun Accounts() = AppShell(
        EnglishTexts,
        ShellData(
            accounts = listOf(mail),
            folderName = "Inbox",
            folderId = 1uL,
            mail = MailListUi.Start,
            version = "0.12.0",
            chosenLanguage = "",
            accountsUi = AccountsUi(passwordsNeeded = setOf(mail.id)),
        ),
        ShellActions(onFolder = { _, _ -> }, onLanguage = {}),
        initialNav = NavState().openPage(SettingsPage.Accounts),
    )

    @Test
    fun accountsLight100() = shoot("settings_mail_account_light_100", false, 1f) { MailCraftTheme { Surface(Modifier.fillMaxSize()) { Accounts() } } }

    @Test
    fun accountsDark200() = shoot("settings_mail_account_dark_200", true, 2f, tall = true) {
        MailCraftTheme { Surface(Modifier.fillMaxSize()) { Accounts() } }
    }
}

private const val TALL = 5200
