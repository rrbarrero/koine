package dev.koine.android.data.chats

import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.ChatMessage
import dev.koine.android.data.model.GroupInfo
import dev.koine.android.data.model.GroupMode
import dev.koine.android.ui.chats.MarkdownBlock
import dev.koine.android.ui.chats.SafeMarkdownParser
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ChatLogicTest {

    private val cards = mapOf(
        "default:cachyos-codex" to AgentCard(
            id = "cachyos-codex",
            namespace = "default",
            kind = "codex",
            host = "cachyos",
            alias = "bloom",
            online = true,
        ),
        "default:ser5-opencode" to AgentCard(
            id = "ser5-opencode",
            namespace = "default",
            kind = "opencode",
            host = "ser5",
            alias = "wisp",
            online = true,
        ),
    )

    private val group = GroupInfo(
        id = "default:koine-dev",
        namespace = "default",
        name = "koine-dev",
        alias = "Koine Dev",
        members = listOf("cachyos-codex", "ser5-opencode"),
        mode = GroupMode(mentionsOnly = true),
    )

    @Test
    fun mentionedMembersMatchesAliasAndIdCaseInsensitive() {
        assertEquals(
            listOf("cachyos-codex"),
            ChatLogic.mentionedMembers(group, cards, "Hey @Bloom, check this"),
        )
        assertEquals(
            listOf("cachyos-codex", "ser5-opencode"),
            ChatLogic.mentionedMembers(group, cards, "@bloom and @ser5-opencode please review"),
        )
        // Emails must not trigger mentions
        assertEquals(
            emptyList<String>(),
            ChatLogic.mentionedMembers(group, cards, "contact foo@bloom.example.com"),
        )
        // No mentions -> empty list (caller omits `to` to reach everyone online)
        assertEquals(
            emptyList<String>(),
            ChatLogic.mentionedMembers(group, cards, "status update for all"),
        )
    }

    @Test
    fun mentionedMembersDisabledWhenMentionsOnlyIsFalse() {
        val openGroup = group.copy(mode = GroupMode(mentionsOnly = false))
        assertEquals(
            emptyList<String>(),
            ChatLogic.mentionedMembers(openGroup, cards, "@bloom hello"),
        )
    }

    @Test
    fun groupMessagesNeverBelongToAgentChat() {
        val groupMsg = ChatMessage(
            id = "m1",
            peer = "default:cachyos-codex",
            direction = "received",
            text = "hi group",
            group = "koine-dev",
        )
        val directMsg = ChatMessage(
            id = "m2",
            peer = "default:cachyos-codex",
            direction = "received",
            text = "hi direct",
            group = null,
        )
        assertFalse(ChatLogic.belongsToAgentChat(groupMsg, "default:cachyos-codex"))
        assertTrue(ChatLogic.belongsToGroupChat(groupMsg, group))
        assertTrue(ChatLogic.belongsToAgentChat(directMsg, "default:cachyos-codex"))
        assertFalse(ChatLogic.belongsToGroupChat(directMsg, group))
    }

    @Test
    fun fyiAndSentDoNotCountAsUnread() {
        val normal = ChatMessage(id = "1", direction = "received", fyi = false)
        val fyi = ChatMessage(id = "2", direction = "received", fyi = true)
        val sent = ChatMessage(id = "3", direction = "sent", fyi = false)
        assertTrue(ChatLogic.countsAsUnread(normal))
        assertFalse(ChatLogic.countsAsUnread(fyi))
        assertFalse(ChatLogic.countsAsUnread(sent))
    }

    @Test
    fun mergeMessageDeduplicatesAndCombinesGroupPeers() {
        val first = ChatMessage(
            id = "msg-100",
            peer = "default:cachyos-codex",
            direction = "sent",
            text = "run tests",
            group = "koine-dev",
        )
        val second = ChatMessage(
            id = "msg-100",
            peer = "default:ser5-opencode",
            direction = "sent",
            text = "run tests",
            group = "koine-dev",
        )
        val merged = ChatLogic.mergeMessage(listOf(first), second, isGroup = true)
        assertEquals(1, merged.size)
        assertEquals(listOf("cachyos-codex", "ser5-opencode"), merged.single().peers)
    }

    @Test
    fun operatorAndLauncherExcludedFromChatAgents() {
        assertFalse(ChatLogic.isChatCapableAgent("operator"))
        assertFalse(ChatLogic.isChatCapableAgent("launcher"))
        assertTrue(ChatLogic.isChatCapableAgent("codex"))
        assertTrue(ChatLogic.isChatCapableAgent("antigravity"))
    }

    @Test
    fun safeMarkdownParsesCodeAndBlocksUnsafeUrls() {
        val md = """
            ## Summary
            Check [docs](https://koine.dev) and [bad](javascript:alert(1)).
            ```kotlin
            val x = 42
            ```
        """.trimIndent()
        val blocks = SafeMarkdownParser.parseBlocks(md)
        assertTrue(blocks[0] is MarkdownBlock.Heading)
        assertTrue(blocks[1] is MarkdownBlock.Paragraph)
        val code = blocks[2] as MarkdownBlock.CodeBlock
        assertEquals("kotlin", code.language)
        assertEquals("val x = 42", code.code)

        assertTrue(SafeMarkdownParser.isSafeHttpUrl("https://koine.dev/docs"))
        assertTrue(SafeMarkdownParser.isSafeHttpUrl("http://localhost:8080"))
        assertFalse(SafeMarkdownParser.isSafeHttpUrl("javascript:alert(1)"))
        assertFalse(SafeMarkdownParser.isSafeHttpUrl("file:///etc/passwd"))
    }
}
