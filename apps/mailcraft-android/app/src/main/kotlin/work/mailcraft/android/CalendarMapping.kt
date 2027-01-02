// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
package work.mailcraft.android

import java.time.DayOfWeek

/** The longest .ics file that is opened into the calendar: what the core reads of a calendar part. */
internal const val ICS_MAX_BYTES = 2 shl 20

/** A series' rule as the core gave it: freq (`daily`...), interval, days (`mon`...), nth weekday, count, end day. */
internal data class RuleFacts(
    val freq: String,
    val interval: UInt,
    val byDay: List<String>,
    val nth: Byte?,
    val count: UInt?,
    val until: String?,
)

/**
 * The editor's reading of a rule. What the editor can't show it keeps ([RepeatDraft.kept]).
 */
internal fun repeatOf(rule: RuleFacts): RepeatDraft {
    val repeat = Repeat.entries.firstOrNull { it.code == rule.freq } ?: return RepeatDraft(kept = true)
    val days = rule.byDay.mapNotNull { code ->
        DayOfWeek.entries.firstOrNull { it.name.take(CODE).equals(code, ignoreCase = true) }
    }
    val end = endOf(rule)
    val interval = rule.interval.toInt()
    val showable = rule.nth == null && days.size == rule.byDay.size &&
        (repeat == Repeat.Weekly || days.isEmpty()) && interval in 1..RepeatDraft.MAX_INTERVAL &&
        (rule.count == null || rule.until == null) && (rule.until == null || end is RepeatEnd.On) &&
        // A count the editor can't hold is kept whole: clamped, a save would shorten the series.
        (rule.count == null || rule.count.toLong() in 1L..RepeatDraft.MAX_COUNT.toLong())
    return RepeatDraft(
        repeat = repeat,
        interval = interval.coerceIn(1, RepeatDraft.MAX_INTERVAL),
        days = days.toSet(),
        end = end,
        kept = !showable,
    )
}

private fun endOf(rule: RuleFacts): RepeatEnd = when {
    rule.count != null -> RepeatEnd.After(rule.count.toInt().coerceIn(1, RepeatDraft.MAX_COUNT))
    rule.until != null -> parseCoreDate(rule.until)?.let { RepeatEnd.On(it) } ?: RepeatEnd.Never
    else -> RepeatEnd.Never
}

private const val CODE = 3

/** How a series repeats, in words; empty for an unknown freq. */
internal fun describeRepeat(freq: String, interval: UInt, texts: Texts): String {
    val n = interval.coerceAtLeast(1u).toULong()
    return when (freq) {
        "daily" -> if (n == 1uL) texts.t("Every day") else texts.tn(n, "Every {n} day", "Every {n} days")
        "weekly" -> if (n == 1uL) texts.t("Every week") else texts.tn(n, "Every {n} week", "Every {n} weeks")
        "monthly" -> if (n == 1uL) texts.t("Every month") else texts.tn(n, "Every {n} month", "Every {n} months")
        "yearly" -> if (n == 1uL) texts.t("Every year") else texts.tn(n, "Every {n} year", "Every {n} years")
        else -> ""
    }
}

private const val MINUTES_IN_DAY = 1440
private const val MINUTES_IN_WEEK = 10080

/** A reminder choice in words. */
internal fun reminderLabel(minutes: Int?, texts: Texts): String = when {
    minutes == null -> texts.t("No reminder")
    minutes == 0 -> texts.t("At the time of the event")
    minutes % MINUTES_IN_WEEK == 0 ->
        texts.tn((minutes / MINUTES_IN_WEEK).toULong(), "{n} week before", "{n} weeks before")
    minutes % MINUTES_IN_DAY == 0 ->
        texts.tn((minutes / MINUTES_IN_DAY).toULong(), "{n} day before", "{n} days before")
    minutes % MINUTES_IN_HOUR == 0 ->
        texts.tn((minutes / MINUTES_IN_HOUR).toULong(), "{n} hour before", "{n} hours before")
    else -> texts.tn(minutes.toULong(), "{n} minute before", "{n} minutes before")
}

/** What an import of a calendar file did, in words. */
internal fun importedNote(events: Int, tasks: Int, texts: Texts): String = when {
    events > 0 && tasks > 0 -> texts.tn(
        events.toULong(),
        "{n} event added to the calendar, and the tasks in the file.",
        "{n} events added to the calendar, and the tasks in the file.",
    )
    events > 0 -> texts.tn(
        events.toULong(),
        "{n} event added to the calendar.",
        "{n} events added to the calendar.",
    )
    tasks > 0 -> texts.tn(tasks.toULong(), "{n} task", "{n} tasks")
    else -> texts.t("The file holds no events.")
}

/** How many events and tasks a calendar file [holds], in words, for the question before an import. */
internal fun importCounts(holds: IcsLook.Holds, texts: Texts): String = listOfNotNull(
    holds.events.takeIf { it > 0 }?.let { texts.tn(it.toULong(), "{n} event", "{n} events") },
    holds.tasks.takeIf { it > 0 }?.let { texts.tn(it.toULong(), "{n} task", "{n} tasks") },
).joinToString(" · ")

/** That events of the owner's are replaced, when what a calendar file [holds] would; null when it only adds. */
internal fun importReplaces(holds: IcsLook.Holds, texts: Texts): String? =
    holds.replaced.takeIf { it > 0 }?.let {
        texts.tn(
            it.toULong(),
            "It replaces {n} event that is in your calendar now.",
            "It replaces {n} events that are in your calendar now.",
        )
    }
