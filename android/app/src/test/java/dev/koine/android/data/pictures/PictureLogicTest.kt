package dev.koine.android.data.pictures

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class PictureLogicTest {

    @Test
    fun `it draws the same pattern as the panel`() {
        // The vectors of the contract.
        for ((id, hash, cells, hue) in listOf(
            Vector("default:reef", 1671365212L, 604, 20f),
            Vector("default:zr-bus", 1989472028L, 28444, 290f),
            Vector("ns:a", 487356740L, 31044, 341f),
        )) {
            assertEquals(id, hash, PictureLogic.hash(id))
            assertEquals(id, cells, PictureLogic.cells(id))
            assertEquals(id, hue, PictureLogic.hue(id))
        }
    }

    @Test
    fun `every pattern is symmetric and has enough to see`() {
        for (i in 0 until 2000) {
            val squares = PictureLogic.squares("team:agent-$i").toSet()
            assertTrue(squares.size >= 5)
            assertEquals(squares, squares.map { (c, r) -> 4 - c to r }.toSet())
            assertTrue(squares.all { (c, r) -> c in 0..4 && r in 0..4 })
        }
    }

    @Test
    fun `the chosen one comes first, then the one of its word`() {
        val pictures = Pictures(words = mapOf("lamp" to "💡"), chosen = mapOf("team:a" to "🦊"))
        assertEquals("🦊", PictureLogic.emoji(pictures, "team:a", "lamp"))
        assertEquals("💡", PictureLogic.emoji(pictures, "team:b", "Lamp2"))
        assertNull(PictureLogic.emoji(pictures, "team:b", "lamp-two"))
        assertNull(PictureLogic.emoji(pictures, "team:b", "42"))
    }

    private data class Vector(val id: String, val hash: Long, val cells: Int, val hue: Float)
}
