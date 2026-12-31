// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
package work.mailcraft.android

import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.semantics

/** The screen reader's actions for [links]; [onList] shows every link, where they do not all fit. */
internal fun Modifier.linkSemantics(env: BodyEnv, links: List<LinkRange>, onList: () -> Unit): Modifier {
    val offered = linkActions(links)
    val labels = linkActionLabels(env.texts, links)
    val actions = offered.actions.mapIndexed { n, (choice, link) ->
        CustomAccessibilityAction(labels[n]) {
            when (choice) {
                LinkChoice.Open -> env.onLink(link)
                LinkChoice.CopyLink -> env.onCopy(link.shown)
                LinkChoice.OpenOriginal -> env.onLink(link.asWritten())
                LinkChoice.CopyOriginal -> env.onCopy(link.asWritten().shown)
            }
            true
        }
    }
    val all = if (offered.more) {
        listOf(
            CustomAccessibilityAction(labels.last()) {
                onList()
                true
            },
        )
    } else {
        emptyList()
    }
    return semantics { customActions = actions + all }
}

/** Every link of a text, for a screen reader when its actions cannot hold them all: each opens its choices. */
@Composable
internal fun LinkList(texts: Texts, links: List<LinkInfo>, onPick: (LinkInfo) -> Unit, onDismiss: () -> Unit) {
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(texts.t("Links")) },
        text = {
            LazyColumn {
                items(links) { link -> TextButton(onClick = { onPick(link) }) { Text(link.shown) } }
            }
        },
        confirmButton = { TextButton(onClick = onDismiss) { Text(texts.t("Cancel")) } },
    )
}
