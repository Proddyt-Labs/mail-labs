// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
package work.mailcraft.android

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.ColorScheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.compositeOver
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp

private val Gutter = 16.dp
private val DotSize = 8.dp
private const val FLAG_TINT = 0.35f

/** What a screen reader says of the row beyond its words: unread, importance, flagged, attachments, conversation. */
internal fun rowDescription(texts: Texts, row: InboxRow): String = listOfNotNull(
    if (row.unread) texts.t("Unread") else null,
    if (row.important) texts.t("High importance") else null,
    if (row.lowImportance) texts.t("Low importance") else null,
    if (row.flagged) texts.t("Flagged") else null,
    if (row.hasAttachments) texts.t("Has attachments") else null,
    if (row.members > 1) {
        texts.tn(row.members.toULong(), "{n} message in the conversation", "{n} messages in the conversation")
    } else {
        null
    },
).joinToString(", ")

/** The heading over the first row of a group: a day or a week in the owner's language, or a category as spelt. */
@Composable
internal fun GroupHeader(texts: Texts, group: String, isCategory: Boolean = false) {
    Text(
        text = if (isCategory) group else texts.t(group),
        style = MaterialTheme.typography.labelLarge,
        color = MaterialTheme.colorScheme.primary,
        modifier = Modifier.fillMaxWidth().padding(horizontal = Gutter, vertical = 6.dp),
    )
}

/** A row not read yet: a pale bar where the sender will be, in the height of a row. */
@Composable
internal fun RowPlaceholder() {
    Box(modifier = Modifier.fillMaxWidth().height(PlaceholderHeight).padding(horizontal = Gutter, vertical = 12.dp)) {
        Box(
            modifier = Modifier
                .fillMaxWidth(PLACEHOLDER_WIDTH)
                .height(BarHeight)
                .background(MaterialTheme.colorScheme.surfaceVariant),
        )
    }
}

private const val PLACEHOLDER_WIDTH = 0.6f
private val PlaceholderHeight = 72.dp
private val BarHeight = 16.dp

/** A red "!" for High importance, a muted down arrow for Low. */
@Composable
internal fun ImportanceMark(row: InboxRow) {
    if (row.important) MarkIcon(ListIcons.Important, MaterialTheme.colorScheme.error)
    if (row.lowImportance) MarkIcon(ListIcons.LowImportance)
}

/**
 * The mark of an unread row. Its place is kept in a read row, so that no text shifts sideways
 * between the two; it has no description of its own (the row says "Unread" once).
 */
@Composable
internal fun UnreadDot(unread: Boolean) {
    val dot = if (unread) Modifier.background(MaterialTheme.colorScheme.primary, CircleShape) else Modifier
    Box(modifier = Modifier.size(DotSize).then(dot))
}

/** The ink of the sender and subject: full for an unread row, softer (still well past 4.5:1) for a read one. */
internal fun rowInk(row: InboxRow, colors: ColorScheme): Color =
    if (row.unread) colors.onSurface else colors.onSurfaceVariant

/** The ink of the time: the accent for an unread row. */
internal fun rowTimeInk(row: InboxRow, colors: ColorScheme): Color =
    if (row.unread) colors.primary else colors.onSurfaceVariant

/** A flagged row is tinted, so it is seen from across the list and not only by its small mark. */
internal fun rowFill(row: InboxRow, colors: ColorScheme): Color {
    if (!row.flagged) return colors.surface
    return colors.errorContainer.copy(alpha = FLAG_TINT).compositeOver(colors.surface)
}

/** The preview, and the categories under it. */
@Composable
internal fun PreviewLines(row: InboxRow) {
    Text(
        row.preview,
        style = MaterialTheme.typography.bodySmall,
        maxLines = 1,
        overflow = TextOverflow.Ellipsis,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
    )
    if (row.categories.isNotEmpty()) {
        Text(
            row.categories.joinToString(" · "),
            style = MaterialTheme.typography.labelSmall,
            color = MaterialTheme.colorScheme.primary,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}
