// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
package work.mailcraft.android

/** What a link offers: the core said which addresses it has, nothing is read from them here. */
internal enum class LinkChoice { Open, CopyLink, OpenOriginal, CopyOriginal }

/** The choices for [link]: the two for its original only where tracking codes came off. */
internal fun linkChoices(link: LinkInfo): List<LinkChoice> =
    if (link.original == null) listOf(LinkChoice.Open, LinkChoice.CopyLink) else LinkChoice.entries

/** [LinkChoice] in the owner's words. */
internal fun LinkChoice.label(texts: Texts): String = when (this) {
    LinkChoice.Open -> texts.t("Open")
    LinkChoice.CopyLink -> texts.t("Copy Link")
    LinkChoice.OpenOriginal -> texts.t("Open Original Link")
    LinkChoice.CopyOriginal -> texts.t("Copy Original Link")
}

/** [this] link as it was written. */
internal fun LinkInfo.asWritten(): LinkInfo = original?.let { LinkInfo(goes, it) } ?: this

/** The links as they open: as written when the owner has "Remove tracking codes" off. */
internal fun linksFor(links: Map<String, LinkInfo>, removeCodes: Boolean): Map<String, LinkInfo> =
    if (removeCodes) links else links.mapValues { it.value.asWritten() }

/** Compose throws, and the app closes, on a 32nd custom action of one node while a screen reader is on. */
private const val MAX_ACTIONS = 31

/** The custom actions of one text, and whether [linkList] has more to offer than they hold. */
internal data class LinkActions(val actions: List<Pair<LinkChoice, LinkInfo>>, val more: Boolean)

/** Every link of a text, each once. */
internal fun linkList(links: List<LinkRange>): List<LinkInfo> = links.map { it.link }.distinct()

/**
 * What a screen reader is offered for the links of a text: to open each place, then to copy it and what
 * its original offers, each address once.
 * Where that is more than one node may have, one is left for the list of every link.
 */
internal fun linkActions(links: List<LinkRange>): LinkActions {
    val all = linkList(links)
    val open = all.distinctBy { it.shown }.map { LinkChoice.Open to it }
    val others = all.flatMap { link -> linkChoices(link).filter { it != LinkChoice.Open }.map { it to link } }
    val every = open + others.distinctBy { (choice, link) ->
        choice to if (choice == LinkChoice.CopyLink) link.shown else link.original
    }
    val more = every.size > MAX_ACTIONS
    return LinkActions(if (more) every.take(MAX_ACTIONS - 1) else every, more)
}
