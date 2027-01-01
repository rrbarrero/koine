package dev.koine.android.data.files

import dev.koine.android.data.model.ChatMessage
import dev.koine.android.data.model.MessageAttachment
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/** Invented data. */
class FilesLogicTest {

    private val files = listOf(
        BusFile(key = "k1", name = "a.txt", namespace = "team", from = "m-1", to = "m-2"),
        BusFile(key = "k2", name = "b.txt", namespace = "team", from = "m-2", group = "web", inTask = true),
        BusFile(key = "k3", name = "c.txt", namespace = "team", from = "operator", to = "m-3"),
    )

    @Test
    fun anAgentHasWhatItSentAndWhatItGot() {
        assertEquals(listOf("k1", "k2"), FilesLogic.shown(files, "team:m-2").map { it.key })
        assertEquals(3, FilesLogic.shown(files, null).size)
        assertTrue(FilesLogic.isOperator(files[2].sender))
    }

    @Test
    fun theChosenAgentStaysWhenItsLastFileGoes() {
        val left = files.filterNot { it.key == "k3" }
        assertTrue("team:m-3" in FilesLogic.agents(left, "team:m-3"))
        assertTrue(FilesLogic.shown(left, "team:m-3").isEmpty())
    }

    @Test
    fun aMessageOffersOnlyWhatIsKeptAndSaysIfItIsATasks() {
        val attached = listOf(MessageAttachment("k2", "b.txt"), MessageAttachment("k9", "z.txt"), MessageAttachment("k1", "a.txt", available = false))
        val asked = FilesLogic.toDelete(attached, files)
        assertEquals(listOf("k2" to true, "k9" to false), asked.map { it.key to it.inTask })
    }

    @Test
    fun aDeletedFileIsNoLongerOffered() {
        val messages = listOf(ChatMessage(id = "m", attachments = listOf(MessageAttachment("k1", "a.txt"), MessageAttachment("k2", "b.txt"))))
        assertEquals(listOf(false, true), FilesLogic.withoutFiles(messages, setOf("k1")).single().attachments.map { it.available })
    }
}
