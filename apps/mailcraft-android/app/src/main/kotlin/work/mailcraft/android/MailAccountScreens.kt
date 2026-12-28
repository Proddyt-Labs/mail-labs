// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
@file:Suppress("MaxLineLength", "TooManyFunctions")

package work.mailcraft.android

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.FilterChip
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.autofill.ContentType
import androidx.compose.ui.layout.layout
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.contentType
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog

private val Gutter = 16.dp
private val Gap = 12.dp
private val Spinner = 28.dp

/** Add Account's first page: whose the account is. */
@Composable
internal fun AccountChoice(texts: Texts, actions: AccountActions) {
    Text(texts.t("What kind of account is it?"), style = MaterialTheme.typography.titleMedium)
    ChoiceCard(texts.t("Microsoft account"), texts.t("Outlook.com, Hotmail and Microsoft 365. You sign in on Microsoft's page."), actions.onMicrosoft)
    ChoiceCard(
        texts.t("Other mail account (IMAP)"),
        texts.t("Any provider that offers IMAP. You sign in with a password, or with an app password where the provider asks for one."),
        actions.mail.onStart,
    )
}

@Composable
private fun ChoiceCard(title: String, text: String, onClick: () -> Unit) {
    Card(
        onClick = onClick,
        modifier = Modifier.fillMaxWidth(),
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceContainer),
    ) {
        Column(modifier = Modifier.padding(Gutter)) {
            Text(title, style = MaterialTheme.typography.titleMedium)
            Text(text, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}

/** A mail account with a password: its address, then its servers and the password. */
@Composable
internal fun MailAccountForm(texts: Texts, state: AddAccountState.Mail, actions: AccountActions) {
    val setup = state.setup
    if (setup == null) {
        AddressFields(texts, state, actions.mail)
    } else {
        ServersAndPassword(texts, state, setup, actions)
    }
    state.notice?.let { NoticeCard(it) }
    if (state.busy) {
        Busy(if (setup == null) texts.t("Looking for your mail servers…") else texts.t("Signing in to your mail servers…"))
        OutlinedButton(onClick = actions.mail.onStop, modifier = Modifier.fillMaxWidth()) { Text(texts.t("Cancel")) }
    } else {
        Button(onClick = actions.mail.onNext, modifier = Modifier.fillMaxWidth()) {
            Text(if (setup == null) texts.t("Continue") else texts.t("Sign in"))
        }
    }
}

@Composable
private fun Busy(text: String) {
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(Gap)) {
        CircularProgressIndicator(modifier = Modifier.size(Spinner))
        Text(text, modifier = Modifier.weight(1f).spoken())
    }
}

/** No taller than half the room there is. */
internal fun Modifier.halfAtMost(): Modifier = layout { measurable, room ->
    val placeable = measurable.measure(room.copy(maxHeight = room.maxHeight / 2))
    layout(placeable.width, placeable.height) { placeable.place(0, 0) }
}

/** A line that comes by itself: a screen reader says it when it does. */
internal fun Modifier.spoken(): Modifier = semantics { liveRegion = LiveRegionMode.Polite }

@Composable
private fun AddressFields(texts: Texts, state: AddAccountState.Mail, actions: MailActions) {
    Text(texts.t("Other mail account (IMAP)"), style = MaterialTheme.typography.titleMedium)
    Field(texts.t("Your name"), state.name, actions.onName)
    Field(
        texts.t("Email address"),
        state.email,
        actions.onEmail,
        KeyboardType.Email,
        texts.t("When you continue, MailCraft looks up the mail servers of the part after the @. The rest of your address isn't sent."),
    )
}

@Composable
private fun ServersAndPassword(texts: Texts, state: AddAccountState.Mail, setup: SetupForm, actions: AccountActions) {
    Text(state.email, style = MaterialTheme.typography.titleMedium)
    val quiet = MaterialTheme.colorScheme.onSurfaceVariant
    if (setup.note.isNotEmpty()) {
        Text(setup.note, style = MaterialTheme.typography.bodyMedium)
    }
    val outside = listOf(setup.incoming, setup.outgoing).filter { it.outside }.map { it.host }.distinct()
    if (!setup.found) {
        NoticeCard(texts.t("MailCraft found no mail servers for this address and guessed the usual names. Check them with your provider before you sign in."))
    } else if (outside.isNotEmpty()) {
        NoticeCard(
            texts.t("Your address's domain names mail servers of another domain: {hosts}. Your password goes there. Sign in only if that is your provider.")
                .replace("{hosts}", outside.joinToString()),
        )
    }
    PasswordField(texts, state.password, actions.mail.onPassword, actions.mail.onNext)
    if (state.showServers) {
        Field(texts.t("User name"), setup.username, { name -> actions.mail.onSetup { it.copy(username = name) } })
        ServerFields(texts, texts.t("Incoming mail server (IMAP)"), setup.incoming) { change -> actions.mail.onSetup { it.copy(incoming = change(it.incoming)) } }
        ServerFields(texts, texts.t("Outgoing mail server (SMTP)"), setup.outgoing) { change -> actions.mail.onSetup { it.copy(outgoing = change(it.outgoing)) } }
    } else {
        Text(
            listOf(setup.service, setup.incoming.host, setup.outgoing.host).filter { it.isNotEmpty() }.joinToString(" · "),
            style = MaterialTheme.typography.bodyMedium,
            color = quiet,
        )
        TextButton(onClick = actions.mail.onShowServers) { Text(texts.t("Change the server settings")) }
    }
    KeepOnPhone(texts, state.keep, actions, enabled = !state.busy)
}

@Composable
private fun ServerFields(texts: Texts, title: String, server: ServerForm, change: ((ServerForm) -> ServerForm) -> Unit) {
    Text(title, style = MaterialTheme.typography.titleSmall)
    Field(texts.t("Server"), server.host, { host -> change { it.copy(host = host, outside = false) } }, KeyboardType.Uri)
    Field(texts.t("Port"), server.port, { port -> change { it.copy(port = port) } }, KeyboardType.Number)
    Row(horizontalArrangement = Arrangement.spacedBy(Gap)) {
        FilterChip(selected = !server.startTls, onClick = { change { it.copy(startTls = false) } }, label = { Text("TLS") })
        FilterChip(selected = server.startTls, onClick = { change { it.copy(startTls = true) } }, label = { Text("STARTTLS") })
    }
}

@Composable
private fun Field(label: String, value: String, onChange: (String) -> Unit, type: KeyboardType = KeyboardType.Text, help: String? = null) {
    OutlinedTextField(
        value = value,
        onValueChange = onChange,
        modifier = Modifier.fillMaxWidth(),
        label = { Text(label) },
        supportingText = help?.let { { Text(it) } },
        singleLine = true,
        keyboardOptions = KeyboardOptions(keyboardType = type, autoCorrectEnabled = false),
    )
}

/**
 * The password: hidden, and the keyboard is told so (it learns nothing of it); its Done signs in, and the owner's
 * password manager may fill it. Its text is in the screen's state alone, never in what is saved of the screen.
 */
@Composable
private fun PasswordField(texts: Texts, password: Typed, onChange: (String) -> Unit, onDone: () -> Unit) {
    OutlinedTextField(
        value = password.text,
        onValueChange = onChange,
        modifier = Modifier.fillMaxWidth().semantics { contentType = ContentType.Password },
        label = { Text(texts.t("Password")) },
        supportingText = { Text(texts.t("Kept only in this phone's secure store.")) },
        singleLine = true,
        visualTransformation = PasswordVisualTransformation(),
        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password, autoCorrectEnabled = false, imeAction = ImeAction.Done),
        keyboardActions = KeyboardActions(onDone = { onDone() }),
    )
}

/**
 * The password of [account] is asked for: the phone has none any more, or its mail server turned the
 * sign-in away with the words [said], which may not be about the password. That one is kept, and tried
 * again on the owner's word.
 */
@Composable
internal fun PasswordNotice(texts: Texts, account: AccountItem, said: String?, actions: MailActions) {
    NoticeCard(listOfNotNull(passwordAsked(texts, account, said), said).joinToString("\n\n"))
    FlowRow {
        TextButton(onClick = { actions.onAskPassword(account) }) { Text(texts.t("Type the password")) }
        if (said != null) TextButton(onClick = { actions.onTryAgain(account) }) { Text(texts.t("Try again")) }
    }
}

private fun passwordAsked(texts: Texts, account: AccountItem, said: String?): String {
    val text = if (said == null) {
        texts.t("MailCraft needs the password of {address}. Nothing is sent or received until you type it.")
    } else {
        texts.t("The mail server of {address} didn't let MailCraft sign in, and didn't say that the password is wrong. If you changed it, type the new one.")
    }
    return text.replace("{address}", account.email)
}

/** Settings › Accounts: the password of an account that signs in with one. (The problems above it quote the server.) */
@Composable
internal fun PasswordRow(texts: Texts, account: AccountItem, needed: Boolean, said: String?, actions: MailActions) {
    if (needed) {
        Text(
            passwordAsked(texts, account, said),
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.error,
        )
    }
    TextButton(onClick = { actions.onAskPassword(account) }) { Text(if (needed) texts.t("Type the password") else texts.t("Change password")) }
}

/** The password of an account typed again: the servers are asked before it takes the place of the old one. */
@Composable
internal fun PasswordCard(texts: Texts, state: PasswordForm, actions: MailActions) {
    Card(colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceContainerHigh)) {
        Column(modifier = Modifier.padding(Gutter), verticalArrangement = Arrangement.spacedBy(Gap)) {
            Text(texts.t("Type the password again"), style = MaterialTheme.typography.titleMedium)
            Text(state.account.email, style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.onSurfaceVariant)
            PasswordField(texts, state.password, actions.onNewPassword, actions.onPasswordNext)
            state.notice?.let { Text(it, modifier = Modifier.spoken(), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.error) }
            if (state.checking) Busy(texts.t("Signing in to your mail servers…"))
            Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) {
                TextButton(onClick = actions.onPasswordCancel) { Text(texts.t("Cancel")) }
                if (!state.checking) TextButton(onClick = actions.onPasswordNext) { Text(texts.t("Sign in")) }
            }
        }
    }
}

@Composable
internal fun PasswordDialog(texts: Texts, state: PasswordForm, actions: MailActions) {
    Dialog(onDismissRequest = { if (!state.checking) actions.onPasswordCancel() }) {
        // (Scrolls: with large text or a short window the buttons stay reachable.)
        Box(modifier = Modifier.verticalScroll(rememberScrollState())) { PasswordCard(texts, state, actions) }
    }
}
