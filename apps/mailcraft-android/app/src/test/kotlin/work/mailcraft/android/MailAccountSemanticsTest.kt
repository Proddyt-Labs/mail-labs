// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
@file:OptIn(InternalComposeUiApi::class)
@file:Suppress("MaxLineLength")

package work.mailcraft.android

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.runtime.Composable
import androidx.compose.ui.InternalComposeUiApi
import androidx.compose.ui.Modifier
import androidx.compose.ui.autofill.ContentType
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import app.cash.paparazzi.DeviceConfig
import app.cash.paparazzi.Paparazzi
import com.android.ide.common.rendering.api.SessionParams
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test

/** What a password manager, the keyboard and a screen reader are told of the password pages. */
class MailAccountSemanticsTest {
    @get:Rule
    val paparazzi = Paparazzi(
        deviceConfig = DeviceConfig.PIXEL_5,
        renderingMode = SessionParams.RenderingMode.NORMAL,
        snapshotHandler = noPictures(),
    )

    private val servers = ServerForm("mail.example.org", "993", startTls = false)
    private val setup = SetupForm("ada@example.org", servers, servers)

    /** Every node of [content], as it is once laid out. */
    private fun nodes(read: (List<SemanticsNode>) -> Unit, content: @Composable () -> Unit) = paparazzi.snapshot {
        MailCraftTheme {
            val view = LocalView.current
            Box(
                Modifier.onGloballyPositioned {
                    val root = (view as? RootForTest)?.semanticsOwner?.unmergedRootSemanticsNode
                    if (root != null) read(all(root))
                },
            ) { Column { content() } }
        }
    }

    private fun all(node: SemanticsNode): List<SemanticsNode> = listOf(node) + node.children.flatMap { all(it) }

    private fun said(nodes: List<SemanticsNode>): List<String> = nodes
        .filter { it.config.getOrNull(SemanticsProperties.LiveRegion) == LiveRegionMode.Polite }
        .flatMap { it.config.getOrNull(SemanticsProperties.Text).orEmpty().map { text -> text.text } }

    private fun passwordField(nodes: List<SemanticsNode>) =
        nodes.firstOrNull { it.config.getOrNull(SemanticsProperties.ContentType) == ContentType.Password }

    @Test
    fun thePasswordOfANewAccount() {
        var signedIn = 0
        var spoken = emptyList<String>()
        val actions = AccountActions(mail = MailActions(onNext = { signedIn++ }))
        val state = AddAccountState.Mail("ada@example.org", "Ada", setup, Typed("invented"), busy = true, notice = "Refused.")
        nodes({ all ->
            spoken = said(all)
            if (signedIn == 0) passwordField(all)?.config?.getOrNull(SemanticsActions.OnImeAction)?.action?.invoke()
        }) { MailAccountForm(EnglishTexts, state, actions) }
        assertEquals("the keyboard's Done signs in", 1, signedIn)
        assertTrue("$spoken", "Refused." in spoken && "Signing in to your mail servers…" in spoken)
    }

    @Test
    fun whatThePhoneKeepsCannotBeChangedWhileTheServersAreAsked() {
        var chips = emptyList<SemanticsNode>()
        val state = AddAccountState.Mail("ada@example.org", "Ada", setup, Typed("invented"))
        for (busy in listOf(false, true)) {
            nodes({ all -> chips = all.filter { it.config.getOrNull(SemanticsProperties.Selected) != null } }) {
                KeepOnPhone(EnglishTexts, state.keep, AccountActions(), enabled = !busy)
            }
            assertEquals(KeepSpan.entries.size + KeepChoice.STORAGE_STEPS.size, chips.size)
            assertEquals(busy, chips.all { it.config.getOrNull(SemanticsProperties.Disabled) != null })
        }
    }

    @Test
    fun thePasswordTypedAgain() {
        var signedIn = 0
        var spoken = emptyList<String>()
        val account = AccountItem(9u, "Ada", "ada@example.org", emptyList(), microsoft = false, passwordSignIn = true)
        nodes({ all ->
            spoken = said(all)
            if (signedIn == 0) passwordField(all)?.config?.getOrNull(SemanticsActions.OnImeAction)?.action?.invoke()
        }) { PasswordCard(EnglishTexts, PasswordForm(account, notice = "Refused."), MailActions(onPasswordNext = { signedIn++ })) }
        assertEquals(1, signedIn)
        assertEquals(listOf("Refused."), spoken)
    }
}
