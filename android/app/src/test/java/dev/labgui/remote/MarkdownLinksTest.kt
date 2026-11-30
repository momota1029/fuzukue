package dev.labgui.remote

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.LinkInteractionListener
import androidx.test.ext.junit.runners.AndroidJUnit4
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class MarkdownLinksTest {
    private fun render(source: String, style: BlockStyle = BlockStyle.Paragraph) =
        styledText(Block(source, style), emptySet(), Color.Blue, Color.Gray, LinkInteractionListener {})

    private fun links(source: String, style: BlockStyle = BlockStyle.Paragraph): List<Triple<String, String, IntRange>> {
        val rendered = render(source, style)
        return rendered.getLinkAnnotations(0, rendered.length).map {
            Triple(rendered.text.substring(it.start, it.end), (it.item as LinkAnnotation.Url).url, it.start until it.end)
        }
    }

    @Test
    fun allowsOnlyExternalSafeSchemes() {
        assertEquals("https", safeLinkUri("https://example.test")?.scheme)
        assertEquals("http", safeLinkUri("http://example.test")?.scheme)
        assertEquals("mailto", safeLinkUri("mailto:person@example.test")?.scheme)
        assertEquals("https://www.example.test", safeLinkUri("www.example.test")?.toString())
        for (value in listOf("javascript:alert(1)", "file:///example", "intent://example.test", "https:///path")) {
            assertNull(safeLinkUri(value))
        }
    }

    @Test
    fun markdownRangesFollowRenderedPositionsAndDestinations() {
        val source = "same [same](http://one.test) [same](https://two.test) [mail](mailto:a@example.test) [bad](file:///example)"
        val rendered = render(source).text
        val actual = links(source)
        val first = rendered.indexOf("same", 5)
        val second = rendered.indexOf("same", first + 4)
        val mail = rendered.indexOf("mail", second + 4)
        assertEquals(listOf(
            Triple("same", "http://one.test", first until first + 4),
            Triple("same", "https://two.test", second until second + 4),
            Triple("mail", "mailto:a@example.test", mail until mail + 4),
        ), actual)
    }

    @Test
    fun bareRangesStopAtJapaneseAndPunctuationAndSkipCode() {
        val source = "前https://example.test/path?q=1。次 http://two.test、mailto:a@example.test） " +
            "`https://example.test/path?q=1` **www.example.test** ftp://www.example.test"
        val rendered = render(source).text
        val expected = listOf("https://example.test/path?q=1", "http://two.test", "mailto:a@example.test", "www.example.test")
        val actual = links(source)
        assertEquals(expected, actual.map { it.first })
        assertEquals(listOf(expected[0], expected[1], expected[2], "https://www.example.test"), actual.map { it.second })
        var cursor = 0
        for ((visible, _, range) in actual) {
            val index = rendered.indexOf(visible, cursor)
            assertEquals(index until index + visible.length, range)
            cursor = range.last + 1
        }
        assertEquals(emptyList<Triple<String, String, IntRange>>(), links("https://example.test", BlockStyle.Code))
        assertEquals(emptyList<Triple<String, String, IntRange>>(), links("`https://example.test`"))
    }
}
