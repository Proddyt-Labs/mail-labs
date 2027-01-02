// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
package work.mailcraft.android

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp

/** The desktop account colour identifies the row visually. TalkBack gets the account itself. */
internal data class RowAccount(val color: UInt?, val label: String)

internal fun rowAccounts(query: MailQuery?, accounts: List<AccountItem>): Map<ULong, RowAccount> {
    if (query?.acrossAccounts != true || accounts.size < 2) return emptyMap()
    return accounts.associate { it.id to RowAccount(it.color, it.email.ifBlank { it.name }) }
}

internal fun accountDescription(status: String, account: RowAccount?): String =
    listOfNotNull(status, account?.label).filter { it.isNotBlank() }.joinToString(", ")

private val StripeWidth = 3.dp
private val StripeInset = 3.dp
private val DotSize = 9.dp
private val DotGap = 8.dp

/** Paint in the existing gutter, so neither the text width nor the row height changes. */
internal fun Modifier.accountStripe(color: UInt?): Modifier {
    if (color == null) return this
    val ink = composeColor(color.rgb())
    return drawBehind {
        val width = StripeWidth.toPx()
        val inset = StripeInset.toPx()
        val x = if (layoutDirection == LayoutDirection.Ltr) inset else size.width - inset - width
        drawRoundRect(
            color = ink,
            topLeft = Offset(x, inset),
            size = Size(width, (size.height - inset - inset).coerceAtLeast(0f)),
            cornerRadius = CornerRadius(width / 2),
        )
    }
}

@Composable
internal fun AccountDot(color: UInt) {
    Spacer(Modifier.padding(end = DotGap).size(DotSize).background(composeColor(color.rgb()), CircleShape))
}
