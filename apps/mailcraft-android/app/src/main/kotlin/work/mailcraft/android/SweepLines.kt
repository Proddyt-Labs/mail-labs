// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
package work.mailcraft.android

/** The core's own limit on a state, with its few separators. */
internal const val MAX_STATE = 256 * 1024 + 16

// lean: the oldest swipe past these is dropped; it is only a count put right at the next change.
internal const val MOST_SWEEPS = 512
internal const val MAX_SWEEPS_FILE = 4 * 1024 * 1024

/** Whether [text] is a state's alphabet: digits, points and commas, nothing of a message. */
internal fun plain(text: String): Boolean = text.all { it in '0'..'9' || it == '.' || it == ',' }

internal fun sweepLine(sweep: Sweep): String =
    if (sweep.message == null) "G ${sweep.account} ${sweep.state}" else "M ${sweep.account} ${sweep.message}"

/** A line of the sweeps file; null when it is not one. */
internal fun parseSweep(line: String): Sweep? {
    val part = line.split(' ', limit = 3)
    val account = part.getOrNull(1)?.toULongOrNull() ?: return null
    return when (part.getOrNull(0)) {
        "M" -> part.getOrNull(2)?.toULongOrNull()?.let { Sweep(account, it, "") }
        "G" -> part.getOrNull(2)?.takeIf { it.isNotEmpty() && it.length <= MAX_STATE && plain(it) }
            ?.let { Sweep(account, null, it) }
        else -> null
    }
}

/** At most [MOST_SWEEPS] lines and [MAX_SWEEPS_FILE] bytes, the newest: what the store can read back. */
internal fun fitSweeps(lines: List<String>): String {
    val newest = ArrayDeque(lines.takeLast(MOST_SWEEPS))
    var size = newest.sumOf { it.length + 1L }
    while (newest.size > 1 && size > MAX_SWEEPS_FILE) size -= newest.removeFirst().length + 1L
    return newest.joinToString("") { it + "\n" }
}

/** Whether [state] is what a summary with this [stood] mark showed. */
internal fun stoodFor(state: String, stood: Int): Boolean =
    state.isNotEmpty() && plain(state) && stateMark(state) == stood
