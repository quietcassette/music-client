package dev.music.client

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.music_android.Track

class ViewTransformsTest {
    private fun t(id: String, title: String, artist: String, dur: UInt?) = Track(id, title, dur, artist, null, null, null, null)
    private val list = listOf(t("1", "Zebra", "Bee", 200u), t("2", "apple", "Cat", 100u), t("3", "Mango", "Ant", null))

    @Test fun sortsWithoutMutatingInput() {
        val before = list.toList()
        assertEquals(listOf("2", "3", "1"), ViewTransforms.apply(list, SortMode.Title, "") { it }.map { it.id })
        assertEquals(listOf("3", "1", "2"), ViewTransforms.apply(list, SortMode.Artist, "") { it }.map { it.id })
        assertEquals(listOf("2", "1", "3"), ViewTransforms.apply(list, SortMode.Duration, "") { it }.map { it.id })
        assertEquals(before, list)
    }
    @Test fun filterMatchesTitleOrArtistCaseInsensitive() {
        assertEquals(listOf("2"), ViewTransforms.apply(list, SortMode.Default, "APP") { it }.map { it.id })
        assertEquals(listOf("3"), ViewTransforms.apply(list, SortMode.Default, "ant") { it }.map { it.id })
        assertEquals(list.map { it.id }, ViewTransforms.apply(list, SortMode.Default, "  ") { it }.map { it.id })
    }
    @Test fun reorderOnlyOnPlainView() {
        assertTrue(ViewTransforms.canReorder(SortMode.Default, ""))
        assertFalse(ViewTransforms.canReorder(SortMode.Title, ""))
        assertFalse(ViewTransforms.canReorder(SortMode.Default, "x"))
    }
    @Test fun formatsTime() { assertEquals("3:05", ViewTransforms.formatTime(185_000)) }
}
