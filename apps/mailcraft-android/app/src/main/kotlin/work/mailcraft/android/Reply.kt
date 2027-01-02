// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
@file:OptIn(ExperimentalLayoutApi::class)

package work.mailcraft.android

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.unit.dp
import uniffi.mailcraft_mobile.ComposeStart

/** A way of answering a message, or continuing a draft, which the composer takes. */
internal enum class Reply { Reply, ReplyAll, Forward, Edit }

private val ReplyGap = 4.dp
private val ReplyPad = PaddingValues(horizontal = 6.dp, vertical = 6.dp)
private val ReplyIconSize = 20.dp
private val ReplyTouch = 48.dp

/** What a button of the bar starts writing: an answer to message [id], or a draft continued. */
internal fun startFor(reply: Reply, id: ULong): ComposeStart = when (reply) {
    Reply.Reply -> ComposeStart.Reply(id)
    Reply.ReplyAll -> ComposeStart.ReplyAll(id)
    Reply.Forward -> ComposeStart.Forward(id)
    Reply.Edit -> ComposeStart.Draft(id)
}

/** What puts the message away from the bar: a draft isn't archived, and without a list nothing is. */
internal fun barTriages(listed: Boolean, draft: Boolean): List<Triage> = when {
    !listed -> emptyList()
    draft -> listOf(Triage.Delete)
    else -> listOf(Triage.Archive, Triage.Delete)
}

/** The answers, then Archive and Delete: an icon over a short label each; large text wraps the row, no label is cut. */
@Composable
internal fun ReplyBar(
    texts: Texts,
    draft: Boolean,
    triages: List<Triage>,
    onTriage: (Triage) -> Unit,
    onReply: (Reply) -> Unit,
) {
    Surface(tonalElevation = 2.dp) {
        FlowRow(
            modifier = Modifier.fillMaxWidth().padding(horizontal = ReplyGap),
            horizontalArrangement = Arrangement.SpaceEvenly,
        ) {
            (if (draft) listOf(Reply.Edit) else Reply.entries.filter { it != Reply.Edit }).forEach { reply ->
                BarButton(replyIcon(reply), replyLabel(texts, reply)) { onReply(reply) }
            }
            triages.forEach { triage ->
                if (triage == Triage.Archive) {
                    BarButton(ListIcons.Archive, texts.t("Archive")) { onTriage(triage) }
                } else {
                    BarButton(ListIcons.Delete, texts.t("Delete")) { onTriage(triage) }
                }
            }
        }
    }
}

@Composable
private fun BarButton(icon: ImageVector, label: String, onClick: () -> Unit) {
    TextButton(
        onClick = onClick,
        modifier = Modifier.heightIn(min = ReplyTouch),
        shape = MaterialTheme.shapes.small,
        contentPadding = ReplyPad,
    ) {
        Column(horizontalAlignment = Alignment.CenterHorizontally) {
            Icon(icon, contentDescription = null, modifier = Modifier.size(ReplyIconSize))
            Text(label, style = MaterialTheme.typography.labelMedium)
        }
    }
}

private fun replyIcon(reply: Reply) = when (reply) {
    Reply.Reply, Reply.ReplyAll -> ListIcons.Reply
    Reply.Forward -> AppIcons.Next
    Reply.Edit -> ListIcons.Drafts
}

internal fun replyLabel(texts: Texts, reply: Reply): String = when (reply) {
    Reply.Reply -> texts.t("Reply")
    Reply.ReplyAll -> texts.t("Reply all")
    Reply.Forward -> texts.t("Forward")
    Reply.Edit -> texts.t("Edit draft")
}
