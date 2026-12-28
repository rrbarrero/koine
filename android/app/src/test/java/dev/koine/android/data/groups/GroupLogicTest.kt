package dev.koine.android.data.groups

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class GroupLogicTest {

    @Test
    fun `validates valid group names`() {
        assertTrue(GroupLogic.isValidGroupName("a"))
        assertTrue(GroupLogic.isValidGroupName("mobile-team"))
        assertTrue(GroupLogic.isValidGroupName("ops_2026-eu"))
        assertTrue(GroupLogic.isValidGroupName("a".repeat(32)))

        assertFalse(GroupLogic.isValidGroupName(""))
        assertFalse(GroupLogic.isValidGroupName("-bad"))
        assertFalse(GroupLogic.isValidGroupName("_bad"))
        assertFalse(GroupLogic.isValidGroupName("Upper"))
        assertFalse(GroupLogic.isValidGroupName("with space"))
        assertFalse(GroupLogic.isValidGroupName("móvil"))
        assertFalse(GroupLogic.isValidGroupName("a".repeat(33)))
    }

    @Test
    fun `suggests valid slug when name has spaces, accents, or uppercase`() {
        val v1 = GroupLogic.validateGroupName("Equipo Móvil")
        assertFalse(v1.isValid)
        assertEquals(GroupNameValidationError.InvalidCharacters, v1.error)
        assertEquals("equipo-movil", v1.suggestion)

        val v2 = GroupLogic.validateGroupName("  Diseño & QA (España) ")
        assertFalse(v2.isValid)
        assertEquals("diseno-qa-espana", v2.suggestion)

        val v3 = GroupLogic.validateGroupName("---leading-dash")
        assertFalse(v3.isValid)
        assertEquals("leading-dash", v3.suggestion)

        val v4 = GroupLogic.validateGroupName("!!!")
        assertFalse(v4.isValid)
        assertNull(v4.suggestion)
    }

    @Test
    fun `validates description UTF-8 byte limit of 4096`() {
        assertTrue(GroupLogic.isValidDescription("a".repeat(4096)))
        assertFalse(GroupLogic.isValidDescription("a".repeat(4097)))

        // Each 'ó' is 2 bytes in UTF-8.
        assertEquals(4096, GroupLogic.descriptionUtf8Bytes("ó".repeat(2048)))
        assertTrue(GroupLogic.isValidDescription("ó".repeat(2048)))
        assertFalse(GroupLogic.isValidDescription("ó".repeat(2049)))
    }
}
