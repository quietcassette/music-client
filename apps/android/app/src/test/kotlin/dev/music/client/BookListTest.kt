package dev.music.client

import org.junit.Assert.assertEquals
import org.junit.Test
import uniffi.music_android.Book
import uniffi.music_android.SeriesPart

class BookListTest {
    private fun book(title: String, author: String, reader: String, series: String? = null, number: Double? = null, added: Long = 0, at: Long = 0, finished: Boolean = false) = Book(
        id = title, title = title, author = author, narrator = reader, series = series.orEmpty(), authors = author.split(", "), narrators = listOf(reader),
        inSeries = listOfNotNull(series?.let { SeriesPart(it, number) }), durationMs = 100_000u, size = 1u, added = added, coverUrl = "", atMs = at.toULong(), finished = finished, heard = 0, kept = false, loading = null,
    )
    private val all = listOf(
        book("Ten", "Ada Writer, Ben Author", "Kim", "Roads", 10.0, 1), book("Two", "Ada Writer", "Sam", "Roads", 2.0, 5, at = 10), book("Unnumbered", "Ada Writer", "Sam", "Roads", null, 2),
        book("Half", "Ada Writer", "Sam", "Roads", 0.5, 3, finished = true), book("Éclair", "Zoë Müller", "Kim", added = 4), book("Don’t Go", "J.R.R. Someone", "Kim", added = 0),
    )
    private fun BookView.names() = books(all).map { it.title }

    @Test fun aSeriesIsInItsOwnOrder() = assertEquals(listOf("Half", "Two", "Ten", "Unnumbered"), BookView(sort = BookSort.Title).to(BookBy.Series, "Roads").names())

    @Test fun aViewShowsItsGroupsThenTheBooksOfOne() {
        fun BookView.shown() = groups(all).map { it.name to it.count }
        assertEquals(listOf("Roads" to 4), BookView().to(BookBy.Series).shown())
        assertEquals("the cover of the first", "Half", BookView().to(BookBy.Series).groups(all.map { it.copy(coverUrl = it.title) }).single().cover)
        assertEquals(listOf("Ada Writer" to 4, "Ben Author" to 1, "J.R.R. Someone" to 1, "Zoë Müller" to 1), BookView().to(BookBy.Author).shown())
        assertEquals(listOf("Zoë Müller" to 1), BookView().to(BookBy.Author).copy(words = "zoe").shown())
        assertEquals("only what the tab has", listOf("Ada Writer" to 1), BookView(Which.Begun).to(BookBy.Author).shown())
        assertEquals(emptyList<String>(), BookView().to(BookBy.Author).names())
        assertEquals(listOf("Ten"), BookView().to(BookBy.Author, "Ben Author").names())
        assertEquals(listOf("Two"), BookView(Which.Begun).to(BookBy.Narrator, "Sam").names())
        assertEquals("", BookView(words = "x").to(BookBy.Series).words)
    }

    @Test fun wordsAreFoundAsTyped() {
        for ((q, title) in listOf("eclair" to "Éclair", "zoe MULLER" to "Éclair", "dont go" to "Don’t Go", "jrr" to "Don’t Go", " roads  ben " to "Ten")) assertEquals(q, listOf(title), BookView(words = q).names())
        assertEquals(6, BookView(words = "  ").names().size)
    }

    @Test fun orders() {
        assertEquals(all.map { it.title }, BookView().names())
        assertEquals(listOf("Don’t Go", "Éclair", "Half", "Ten", "Two", "Unnumbered"), BookView(sort = BookSort.Title).names())
        assertEquals(listOf("Two", "Éclair", "Half", "Unnumbered", "Ten", "Don’t Go"), BookView(sort = BookSort.Added).names())
        assertEquals("Éclair", BookView(sort = BookSort.Author).names().last())
    }
}
