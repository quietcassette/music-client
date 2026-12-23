package dev.music.client

import uniffi.music_android.Track

/** Library list sort/filter (16.5): always a derived view, never a mutation of the stored order. */
enum class SortMode(val label: String) {
    Default("Default order"), Title("Title"), Artist("Artist"), Duration("Duration");
}

object ViewTransforms {
    /** Returns a new list; [Default] with an empty filter returns the input order unchanged. */
    fun <T> apply(items: List<T>, sort: SortMode, filter: String, track: (T) -> Track): List<T> {
        val f = filter.trim()
        val filtered = if (f.isEmpty()) items else items.filter {
            val t = track(it)
            t.title.contains(f, ignoreCase = true) || t.artistName.contains(f, ignoreCase = true) ||
                (t.albumTitle?.contains(f, ignoreCase = true) == true)
        }
        return when (sort) {
            SortMode.Default -> filtered
            SortMode.Title -> filtered.sortedBy { track(it).title.lowercase() }
            SortMode.Artist -> filtered.sortedWith(compareBy({ track(it).artistName.lowercase() }, { track(it).title.lowercase() }))
            SortMode.Duration -> filtered.sortedBy { track(it).durationS ?: UInt.MAX_VALUE }
        }
    }

    /** Reordering is only meaningful on the real order: no sort and no filter. */
    fun canReorder(sort: SortMode, filter: String) = sort == SortMode.Default && filter.isBlank()

    fun formatTime(ms: Long): String {
        val s = (ms / 1000).coerceAtLeast(0)
        return if (s < 3600) "%d:%02d".format(s / 60, s % 60) else "%d:%02d:%02d".format(s / 3600, s / 60 % 60, s % 60)
    }
}
