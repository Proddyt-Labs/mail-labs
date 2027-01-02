// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
package work.mailcraft.android

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

/**
 * Add Account for a mail account with a password (IMAP and SMTP), and the password of such an
 * account typed again: the address, the servers found for it, the check of both. It shares its
 * state ([ui]) with [AccountsController], which hands over here. Leaving a page calls off what it
 * waits for, and the core keeps nothing of a set-up that was called off. [ready] is told of an
 * account that is in, or has its new password: whether it is new, and what the phone keeps of it.
 */
internal class MailAccountSetup(
    private val api: AccountsApi,
    private val scope: CoroutineScope,
    private val texts: Texts,
    private val ui: MutableStateFlow<AccountsUi>,
    private val ready: suspend (account: ULong, keep: KeepChoice, added: Boolean) -> Unit,
) {
    /** The look-up or the check under way. */
    private var job: Job? = null
    private var passwordJob: Job? = null

    /** The set-up that was called off while its servers were asked: it may have been too late. */
    private var calledOff: AddAccountState.Mail? = null

    fun start() = ui.update { it.copy(add = AddAccountState.Mail()) }

    /** The page before this one, or null when Add Account is left altogether. */
    fun back() {
        stop()
        ui.update { state ->
            val add = state.add
            val before = if (add is AddAccountState.Mail && add.setup != null) {
                AddAccountState.Mail(email = add.email, name = add.name, keep = add.keep)
            } else {
                AddAccountState.Choice
            }
            state.copy(add = before)
        }
    }

    /** Calls off what is under way; the page stays with what was typed. */
    fun stop() {
        val add = ui.value.add as? AddAccountState.Mail
        if (add?.busy == true && add.setup != null) calledOff = add
        job?.cancel()
        job = null
        change { it.copy(busy = false) }
    }

    /**
     * The accounts as they are now: one whose adding was called off just too late is among them.
     * It is in, and the screen says so instead of offering a form that can only answer that it is
     * there already.
     */
    fun accountsShown(accounts: List<AccountItem>) {
        val form = calledOff ?: return
        val email = form.email.trim()
        val added = accounts.find { it.passwordSignIn && it.email.equals(email, ignoreCase = true) } ?: return
        calledOff = null
        ui.update { state ->
            val add = state.add
            val shown = add is AddAccountState.Mail && add.email == form.email
            if (shown) state.copy(add = AddAccountState.Done(added.id)) else state
        }
        scope.launch { ready(added.id, form.keep, true) }
    }

    fun change(changed: (AddAccountState.Mail) -> AddAccountState.Mail) = ui.update { state ->
        val add = state.add
        if (add is AddAccountState.Mail) state.copy(add = changed(add)) else state
    }

    /** What the owner types: not while the servers are asked, so that what is checked is what is shown. */
    fun typed(changed: (AddAccountState.Mail) -> AddAccountState.Mail) =
        change { if (it.busy) it else changed(it).copy(notice = null) }

    /** Continue: the servers of the address are looked for, or the servers shown are signed in to. */
    fun next() {
        val form = ui.value.add as? AddAccountState.Mail ?: return
        if (form.busy) return
        val problem = problemOf(form, texts)
        if (problem != null) {
            change { it.copy(notice = problem) }
            return
        }
        calledOff = null
        change { it.copy(busy = true, notice = null) }
        job = scope.launch { if (form.setup == null) find(form) else add(form) }
    }

    private suspend fun find(form: AddAccountState.Mail) {
        val found = api.findServers(form.email)
        ui.update { state ->
            val add = state.add as? AddAccountState.Mail ?: return@update state
            val next = when (found) {
                is LookupResult.Servers -> add.copy(setup = found.setup, showServers = !found.setup.found, busy = false)
                LookupResult.Microsoft -> AddAccountState.Form(add.email, Notice.UseMicrosoft, add.keep)
                is LookupResult.Refused -> {
                    val why = found.reason.ifBlank { texts.t("Type your whole e-mail address.") }
                    add.copy(busy = false, notice = why)
                }
            }
            state.copy(add = next)
        }
    }

    private suspend fun add(form: AddAccountState.Mail) {
        val result = api.addMail(form)
        if (result is MailResult.Ready) {
            ui.update { it.copy(add = AddAccountState.Done(result.account)) }
            // (Apart from this job, which leaving the screen calls off.)
            scope.launch { ready(result.account, form.keep, true) }
        } else {
            change { it.copy(busy = false, notice = mailNotice(texts, result)) }
        }
    }

    /** The account's password is asked for (its server refused the one kept, or the owner wants another). */
    fun askPassword(account: AccountItem) = ui.update { state ->
        if (state.password != null) state else state.copy(password = PasswordForm(account))
    }

    fun password(text: String) = passwordForm {
        if (it.checking) it else it.copy(password = Typed(text), notice = null)
    }

    fun passwordCancel() {
        passwordJob?.cancel()
        passwordJob = null
        ui.update { it.copy(password = null) }
    }

    fun passwordNext() {
        val form = ui.value.password ?: return
        if (form.checking) return
        if (form.password.text.isEmpty()) {
            passwordForm { it.copy(notice = texts.t("Type the password.")) }
            return
        }
        passwordForm { it.copy(checking = true, notice = null) }
        passwordJob = scope.launch {
            val account = form.account.id
            val result = api.enterPassword(account, form.password)
            if (result is MailResult.Ready) {
                ui.update { it.copy(password = null, passwordsNeeded = it.passwordsNeeded - account) }
                scope.launch { ready(account, KeepChoice(), false) }
            } else {
                passwordForm { it.copy(checking = false, notice = mailNotice(texts, result)) }
            }
        }
    }

    private fun passwordForm(changed: (PasswordForm) -> PasswordForm) = ui.update { state ->
        state.password?.let { state.copy(password = changed(it)) } ?: state
    }
}

/** What is missing in [form] before its servers can be asked, or null. */
internal fun problemOf(form: AddAccountState.Mail, texts: Texts): String? {
    val setup = form.setup
    return when {
        setup == null -> null
        form.password.text.isEmpty() -> texts.t("Type the password.")
        listOf(setup.incoming, setup.outgoing).any { portOf(it.port) == null } ->
            texts.t("A port is a number from 1 to 65535")
        else -> null
    }
}
