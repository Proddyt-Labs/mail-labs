// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
@file:Suppress("MaxLineLength")

package work.mailcraft.android

import uniffi.mailcraft_mobile.Core
import uniffi.mailcraft_mobile.CoreException
import uniffi.mailcraft_mobile.MailAccountOutcome
import uniffi.mailcraft_mobile.MailLookup
import uniffi.mailcraft_mobile.MailServer
import uniffi.mailcraft_mobile.MailSetup
import uniffi.mailcraft_mobile.ServerSecurity

/**
 * A password while it is typed. It lives in the memory of a screen's state only: it says nothing of
 * itself, so that no log or error can hold it, and it is never put in a saved instance state.
 */
internal class Typed(val text: String = "") {
    override fun equals(other: Any?): Boolean = other is Typed && other.text == text

    override fun hashCode(): Int = 0

    override fun toString(): String = "Typed"
}

/** A mail server as the form has it; the port is as typed. */
internal data class ServerForm(val host: String, val port: String, val startTls: Boolean, val outside: Boolean = false)

/** The servers of an address, as the core found them and as the owner changed them. */
internal data class SetupForm(
    val username: String,
    val incoming: ServerForm,
    val outgoing: ServerForm,
    /** The provider's name when it is one the core knows, else empty. */
    val service: String = "",
    /** False for a guess at the usual names. */
    val found: Boolean = true,
    /** What the owner should know before typing the password; may be empty. */
    val note: String = "",
)

/** What looking for an address's servers came to. */
internal sealed interface LookupResult {
    class Servers(val setup: SetupForm) : LookupResult

    /** The address's mail is Microsoft's: it signs in on Microsoft's page. */
    data object Microsoft : LookupResult

    class Refused(val reason: String) : LookupResult
}

/** What adding an account with a password, or typing its password again, came to. */
internal sealed interface MailResult {
    class Ready(val account: ULong) : MailResult

    class PasswordRefused(val reason: String) : MailResult

    class Failed(val reason: String) : MailResult
}

/**
 * The accounts that wait for the owner to sign in or type their password ([needed]), what the mail
 * server of one of them said when it may not be the password ([said]), and the last rounds' problems,
 * all of them and by account ([problemsOf]).
 */
internal data class SyncState(
    val needed: Set<ULong>,
    val problems: List<String>,
    val said: Map<ULong, String> = emptyMap(),
    val problemsOf: Map<ULong, List<String>> = emptyMap(),
)

/** The password of an account typed again. */
internal data class PasswordForm(
    val account: AccountItem,
    val password: Typed = Typed(),
    val checking: Boolean = false,
    val notice: String? = null,
)

private const val LAST_PORT = 65535

/** A port as typed, or null when it isn't one. */
internal fun portOf(text: String): UShort? = text.trim().toIntOrNull()?.takeIf { it in 1..LAST_PORT }?.toUShort()

/** The servers for the core, or null while a port isn't one. */
internal fun SetupForm.toCore(email: String): MailSetup? {
    fun server(form: ServerForm): MailServer? = portOf(form.port)?.let {
        MailServer(form.host, it, if (form.startTls) ServerSecurity.START_TLS else ServerSecurity.TLS, form.outside)
    }
    val incoming = server(incoming) ?: return null
    val outgoing = server(outgoing) ?: return null
    return MailSetup(email, username, incoming, outgoing, service, found, note)
}

internal fun MailSetup.toForm() =
    SetupForm(username, incoming.toForm(), outgoing.toForm(), service, found = found, note = note)

internal fun MailServer.toForm() = ServerForm(host, port.toString(), security == ServerSecurity.START_TLS, outside)

/** The accounts with a password, asked of the core: the part of [CoreAccounts] that is theirs. */
internal class CoreMailAccounts(private val core: Core) {
    suspend fun find(email: String): LookupResult = try {
        when (val found = core.findMailServers(email)) {
            is MailLookup.Servers -> LookupResult.Servers(found.setup.toForm())
            is MailLookup.Microsoft -> LookupResult.Microsoft
            is MailLookup.Refused -> LookupResult.Refused(found.reason)
        }
    } catch (_: CoreException) {
        LookupResult.Refused("")
    }

    suspend fun add(form: AddAccountState.Mail): MailResult {
        val setup = form.setup?.toCore(form.email) ?: return MailResult.Failed("")
        return asked { core.addMailAccount(setup, form.name, form.password.text, form.keep.toCore()) }
    }

    suspend fun enterPassword(account: ULong, password: Typed): MailResult =
        asked { core.enterPassword(account, password.text) }

    suspend fun syncState(): SyncState? = try {
        core.syncStatus().let { status ->
            val said = status.accounts.filter { it.passwordSaid.isNotEmpty() }.associate { it.account to it.passwordSaid }
            SyncState(status.needsSignIn.toSet(), status.messages, said, status.accounts.associate { it.account to it.messages })
        }
    } catch (_: CoreException) {
        null
    }

    private suspend fun asked(ask: suspend () -> MailAccountOutcome): MailResult = try {
        when (val outcome = ask()) {
            is MailAccountOutcome.Ready -> MailResult.Ready(outcome.account)
            is MailAccountOutcome.PasswordRefused -> MailResult.PasswordRefused(outcome.reason)
            is MailAccountOutcome.Failed -> MailResult.Failed(outcome.reason)
        }
    } catch (_: CoreException) {
        MailResult.Failed("")
    }
}

/** Why an account with a password wasn't added, or its password not taken, in plain words. */
internal fun mailNotice(texts: Texts, result: MailResult): String? {
    fun said(text: String, reason: String) = text + reason.takeIf { it.isNotBlank() }?.let { "\n$it" }.orEmpty()
    return when (result) {
        is MailResult.Ready -> null
        is MailResult.PasswordRefused -> {
            val refused = texts.t("The mail server didn't accept this user name and password. Check them and try again.")
            said(refused, result.reason)
        }
        is MailResult.Failed -> said(texts.t("MailCraft couldn't sign in to the mail servers. Nothing was kept."), result.reason)
    }
}
