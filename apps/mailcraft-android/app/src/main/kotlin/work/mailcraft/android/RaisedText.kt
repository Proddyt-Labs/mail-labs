// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
package work.mailcraft.android

import androidx.compose.ui.text.style.BaselineShift
import uniffi.mailcraft_mobile.SpanView

/** How much of its size the phone's own font (Roboto) takes above the baseline. */
internal const val ASCENT = 0.928f

private const val HUNDREDTHS = 100f

/** After each line break: a text cut there is one piece for each line it is on. */
private val LINE_START = Regex("(?<=\n)")

/** The text of a span on one line, and how far it is shifted. */
internal class RaisedPart(val text: String, val shift: BaselineShift?)

/** Whether [text] of a span is text on the line, which a superscript beside it is raised from. */
private fun onLine(span: SpanView, text: String): Boolean = span.rise.toInt() == 0 && text.isNotBlank()

/**
 * The parts of each span, a line at a time. What a superscript stands beside is on its own line: the last
 * text on the line before it, else the first after it.
 */
internal fun raisedParts(spans: List<SpanView>, base: Int): List<List<RaisedPart>> {
    val texts = spans.map { it.text.split(LINE_START) }
    val firsts = firstSizes(spans, texts, base)
    var line = 0
    var beside = firsts.first()
    return spans.zip(texts) { span, parts ->
        parts.mapIndexed { n, part ->
            if (n > 0) {
                line += 1
                beside = firsts[line]
            }
            if (onLine(span, part)) beside = sizeOf(span) ?: base
            RaisedPart(part, shiftOf(span, beside, base))
        }.filter { it.text.isNotEmpty() }
    }
}

/** The size of the first text on each line: [base] when nothing is on it. */
private fun firstSizes(spans: List<SpanView>, texts: List<List<String>>, base: Int): List<Int> {
    val firsts = mutableListOf<Int?>(null)
    for ((span, parts) in spans.zip(texts)) {
        for ((n, part) in parts.withIndex()) {
            if (n > 0) firsts += null
            if (firsts.last() == null && onLine(span, part)) firsts[firsts.lastIndex] = sizeOf(span) ?: base
        }
    }
    return firsts.map { it ?: base }
}

/**
 * Superscript and subscript: a shift up, or below 0 down; null for text on its line. The core counts in
 * the size of the text on the line ([beside]). Compose shifts a text before it gives it a size of its own,
 * so it counts in the ascent of the paragraph's text ([base]), whatever size the raised text has.
 */
internal fun shiftOf(span: SpanView, beside: Int, base: Int): BaselineShift? =
    span.rise.toInt().takeIf { it != 0 }?.let { BaselineShift(it / HUNDREDTHS * beside / (base * ASCENT)) }
