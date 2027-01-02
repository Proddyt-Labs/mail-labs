// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
package work.mailcraft.android

import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable

/** Asks before mail is deleted for good, in the desktop's words. */
@Composable
internal fun DeleteForGood(texts: Texts, question: DeleteQuestion, onAnswer: (Boolean) -> Unit) {
    AlertDialog(
        onDismissRequest = { onAnswer(false) },
        title = { Text(texts.t("Delete Permanently")) },
        text = { Text(deleteQuestionText(texts, question)) },
        confirmButton = { TextButton(onClick = { onAnswer(true) }) { Text(texts.t("Delete")) } },
        dismissButton = { TextButton(onClick = { onAnswer(false) }) { Text(texts.t("Cancel")) } },
    )
}

/** The question's words: of a set, only those that would go for good are counted. */
internal fun deleteQuestionText(texts: Texts, question: DeleteQuestion): String {
    val n = question.forGood.toULong()
    val what = if (question.ids.size == 1) {
        texts.t("This message will be permanently deleted.")
    } else {
        texts.tn(n, "{n} message will be permanently deleted.", "{n} messages will be permanently deleted.")
    }
    val too = if (question.forGood == 1) {
        texts.t("It is removed from the mail server too, and that can't be undone.")
    } else {
        texts.t("They are removed from the mail server too, and that can't be undone.")
    }
    return "$what $too"
}

/** The owner answered [question]: on [yes], its messages are deleted, no more of them for good than it said. */
internal suspend fun MailListController.answer(question: DeleteQuestion, yes: Boolean) {
    if (putAway(question) && yes) triage(Triage.Delete, emptyList(), question)
}

/**
 * Makes [triage] to [ids]: 0 when done, null when not. A Delete that would remove more than [agreed]
 * of them for good does nothing and says how many.
 */
internal suspend fun MailSource.make(triage: Triage, ids: List<ULong>, agreed: Int): Int? = when {
    triage == Triage.Delete -> delete(ids, agreed)
    run(triage.command(), jsonText(triage.params(ids))) -> 0
    else -> null
}

/** This list with no offer to undo. */
internal fun MailListUi.withoutUndo(): MailListUi = if (notice?.notice?.undoable == true) copy(notice = null) else this
