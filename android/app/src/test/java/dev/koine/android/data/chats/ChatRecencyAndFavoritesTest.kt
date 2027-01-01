package dev.koine.android.data.chats

import dev.koine.android.data.model.AgentCard
import dev.koine.android.data.model.AgentConversationSummary
import dev.koine.android.data.model.ApiError
import dev.koine.android.data.model.ApiResult
import dev.koine.android.data.model.ApprovalItem
import dev.koine.android.data.model.ConversationsActivityResponse
import dev.koine.android.data.model.GroupConversationSummary
import dev.koine.android.data.model.GroupInfo
import dev.koine.android.data.model.KoineJson
import dev.koine.android.data.model.QuotaPause
import dev.koine.android.data.network.KoineHttpClient
import dev.koine.android.data.network.SseEvent
import dev.koine.android.data.network.SseEventParser
import dev.koine.android.data.storage.SessionStorage
import dev.koine.android.data.storage.StoredSession
import kotlinx.coroutines.test.runTest
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.time.Instant

class ChatRecencyAndFavoritesTest {

    private val nowMs = Instant.parse("2026-12-28T11:00:00Z").toEpochMilli()

    @Test
    fun `previewText strips markdown and truncates to 160 chars`() {
        assertEquals(
            "Check docs and main.kt now",
            ChatLogic.previewText("## Check **docs** and `main.kt` [now](https://example.com/path)"),
        )
        assertEquals(
            "Truncated link",
            ChatLogic.previewText("[Truncated link](https://example.com/very/long/url"),
        )
        assertEquals(
            "run cargo test",
            ChatLogic.previewText("> ```bash\nrun cargo test\n```"),
        )
        val longText = "a".repeat(200)
        assertEquals(160, ChatLogic.previewText(longText).length)
    }

    @Test
    fun `orders waiting first, then favorites, then mixed recent without unread altering order`() {
        val cards = listOf(
            AgentCard(id = "a-wait", alias = "Waiter", kind = "claude", online = true),
            AgentCard(id = "a-fav-old", alias = "FavOld", kind = "claude", online = false),
            AgentCard(id = "a-unread-old", alias = "UnreadOld", kind = "codex", online = true),
            AgentCard(id = "a-read-new", alias = "ReadNew", kind = "claude", online = false),
            AgentCard(id = "a-silent", alias = "SilentAgent", kind = "claude", online = true),
        ).associateBy { it.identity }

        val groups = listOf(
            GroupInfo(id = "default:g-fav-new", namespace = "default", name = "g-fav-new", members = listOf("a-read-new")),
            GroupInfo(id = "default:g-mid", namespace = "default", name = "g-mid", members = listOf("a-unread-old")),
            GroupInfo(id = "default:g-empty-b", namespace = "default", name = "g-empty-b"),
            GroupInfo(id = "default:g-empty-a", namespace = "default", name = "g-empty-a"),
        )

        val agentSummaries = listOf(
            AgentConversationSummary(
                peer = "default:a-fav-old",
                lastAt = "2026-12-28T09:00:00Z",
                unread = 0,
                lastText = "Older favorite",
                lastDirection = "received",
            ),
            AgentConversationSummary(
                peer = "default:a-unread-old",
                lastAt = "2026-12-28T09:30:00Z",
                unread = 5, // Must NOT jump ahead of newer read chats!
                lastText = "Unread older",
                lastDirection = "received",
            ),
            AgentConversationSummary(
                peer = "default:a-read-new",
                lastAt = "2026-12-28T10:50:00Z",
                unread = 0,
                lastText = "Newest message",
                lastDirection = "sent",
            ),
        )

        val groupSummaries = listOf(
            GroupConversationSummary(
                namespace = "default",
                name = "g-fav-new",
                lastAt = "2026-12-28T10:40:00Z",
                unread = 0,
                lastText = "Group fav newest",
                lastDirection = "received",
                lastFrom = "a-read-new",
            ),
            GroupConversationSummary(
                namespace = "default",
                name = "g-mid",
                lastAt = "2026-12-28T10:15:00Z",
                unread = 0,
                lastText = "Group middle",
                lastDirection = "received",
                lastFrom = "a-unread-old",
            ),
        )

        val approvals = listOf(
            ApprovalItem(
                id = "apr-1",
                agent = "default:a-wait",
                tool = "Bash",
                summary = "cargo test",
                expiresAt = "2026-12-28T11:05:00Z",
            ),
        )

        val favorites = setOf(
            "agent:default:a-wait", // Waiting favorite appears ONLY in waiting!
            "agent:default:a-fav-old",
            "group:default:g-fav-new",
        )

        val sections = ChatLogic.buildChatListSections(
            agentSummaries = agentSummaries,
            groupSummaries = groupSummaries,
            groups = groups,
            cards = cards,
            hostLabels = emptyMap(),
            approvals = approvals,
            favorites = favorites,
            query = "",
            nowMs = nowMs,
        )

        // 1. Waiting
        assertEquals(listOf("agent:default:a-wait"), sections.waiting.map { it.target.key })
        assertTrue(sections.waiting[0].isFavorite)

        // 2. Favorites (mixed group + agent, newest first, excluding waiting)
        assertEquals(
            listOf("group:default:g-fav-new", "agent:default:a-fav-old"),
            sections.favorites.map { it.target.key },
        )
        assertEquals("ReadNew", sections.favorites[0].lastFromDisplayName)

        // 3. Recent (mixed agents + groups by recency; unread does NOT alter order;
        //    silent agent excluded; empty groups at the end sorted by name)
        assertEquals(
            listOf(
                "agent:default:a-read-new",
                "group:default:g-mid",
                "agent:default:a-unread-old",
                "group:default:g-empty-a",
                "group:default:g-empty-b",
            ),
            sections.recent.map { it.target.key },
        )
    }

    @Test
    fun `tie breaks by name, shows favorite without messages, and search finds silent agents`() {
        val cards = listOf(
            AgentCard(id = "z-agent", alias = "Zeta", kind = "claude", online = true),
            AgentCard(id = "a-agent", alias = "Alpha", kind = "claude", online = true),
            AgentCard(id = "fav-empty", alias = "StarEmpty", kind = "codex", online = false),
            AgentCard(id = "silent", alias = "HiddenBot", kind = "claude", online = true),
        ).associateBy { it.identity }

        val summaries = listOf(
            AgentConversationSummary(peer = "default:z-agent", lastAt = "2026-12-28T10:00:00Z"),
            AgentConversationSummary(peer = "default:a-agent", lastAt = "2026-12-28T10:00:00Z"),
        )

        val sections = ChatLogic.buildChatListSections(
            agentSummaries = summaries,
            groupSummaries = emptyList(),
            groups = emptyList(),
            cards = cards,
            hostLabels = emptyMap(),
            favorites = setOf("agent:default:fav-empty"),
            query = "",
            nowMs = nowMs,
        )

        // Favorite without messages still shows in favorites
        assertEquals(listOf("agent:default:fav-empty"), sections.favorites.map { it.target.key })
        // Tie break by name ascending (Alpha before Zeta); silent agent hidden
        assertEquals(
            listOf("agent:default:a-agent", "agent:default:z-agent"),
            sections.recent.map { it.target.key },
        )

        // Search finds silent agent
        val searched = ChatLogic.buildChatListSections(
            agentSummaries = summaries,
            groupSummaries = emptyList(),
            groups = emptyList(),
            cards = cards,
            hostLabels = emptyMap(),
            query = "hidden",
            nowMs = nowMs,
        )
        assertEquals(listOf("agent:default:silent"), searched.recent.map { it.target.key })
    }

    @Test
    fun `handles older koined v0_26_0 response without last_star fields or favorites`() {
        val legacyJson = """
            {
              "agents": [{"peer": "default:a1", "last_at": "2026-12-28T10:00:00Z", "unread": 2}],
              "groups": [{"namespace": "default", "name": "dev", "last_at": "2026-12-28T09:50:00Z", "unread": 0}]
            }
        """.trimIndent()
        val parsed = KoineJson.decodeFromString<ConversationsActivityResponse>(legacyJson)
        assertNull(parsed.favorites)
        assertNull(parsed.agents[0].lastText)
        assertEquals(0, parsed.agents[0].lastFiles)

        val cards = mapOf(
            "default:a1" to AgentCard(
                id = "a1",
                alias = "Reef",
                kind = "claude",
                host = "mac",
                online = true,
                quotaPause = QuotaPause(since = "2026-12-28T09:55:00Z", windows = listOf("5h")),
            ),
        )
        val sections = ChatLogic.buildChatListSections(
            agentSummaries = parsed.agents,
            groupSummaries = parsed.groups,
            groups = listOf(GroupInfo(id = "default:dev", namespace = "default", name = "dev")),
            cards = cards,
            hostLabels = mapOf("mac" to "MacBook"),
            favorites = emptySet(),
            nowMs = nowMs,
        )
        assertEquals(2, sections.recent.size)
        assertFalse(sections.recent[0].hasLastMessagePreview)
        assertNotNull(sections.recent[0].quotaPause)
    }

    @Test
    fun `parses SSE favorites event`() {
        val ev = SseEventParser.parse(
            "favorites",
            """[{"kind":"agent","id":"default:mac-claude"},{"kind":"group","id":"default:ops"}]""",
        )
        assertTrue(ev is SseEvent.Favorites)
        val items = (ev as SseEvent.Favorites).items
        assertEquals(2, items.size)
        assertEquals("agent:default:mac-claude", items[0].key)
        assertEquals("group:default:ops", items[1].key)
    }

    @Test
    fun `http client sends PUT and DELETE favorites with CSRF and maps 404 and 409`() = runTest {
        val server = MockWebServer()
        server.start()
        try {
            val baseUrl = server.url("").toString().trimEnd('/')
            val storage = object : SessionStorage {
                private var s: StoredSession? = StoredSession(baseUrl, "cookie", "admin")
                override fun saveLastServerUrl(serverUrl: String) {}
                override fun loadLastServerUrl(): String = baseUrl
                override fun saveSession(serverUrl: String, cookie: String, username: String) {
                    s = StoredSession(serverUrl, cookie, username)
                }
                override fun loadSession(): StoredSession? = s
                override fun clearSessionKeepServerUrl() { s = null }
            }
            val client = KoineHttpClient(storage, allowDevLocalhostTls = false, customClient = OkHttpClient())
            server.enqueue(
                MockResponse().setResponseCode(200)
                    .setBody("""{"username":"admin","csrf":"c1","expires_at":"2026-12-29T00:00:00Z"}"""),
            )
            assertTrue(client.restoreSession() is ApiResult.Success)
            server.takeRequest()

            server.enqueue(MockResponse().setResponseCode(204))
            assertTrue(client.addFavorite("agent", "default:mac-claude") is ApiResult.Success)
            val putReq = server.takeRequest()
            assertEquals("PUT", putReq.method)
            assertEquals("/api/v1/admin/favorites/agent/default%3Amac-claude", putReq.path)
            assertEquals("c1", putReq.getHeader("x-koine-csrf"))

            server.enqueue(MockResponse().setResponseCode(204))
            assertTrue(client.removeFavorite("group", "default:ops") is ApiResult.Success)
            val delReq = server.takeRequest()
            assertEquals("DELETE", delReq.method)
            assertEquals("/api/v1/admin/favorites/group/default%3Aops", delReq.path)

            server.enqueue(MockResponse().setResponseCode(404).setBody("""{"error":"not found"}"""))
            val notFound = client.addFavorite("agent", "default:missing")
            assertTrue(notFound is ApiResult.Failure && notFound.error is ApiError.NotFound)

            server.enqueue(MockResponse().setResponseCode(409).setBody("""{"error":"limit"}"""))
            val conflict = client.addFavorite("agent", "default:too-many")
            assertTrue(conflict is ApiResult.Failure && conflict.error is ApiError.Conflict)
        } finally {
            server.shutdown()
        }
    }

    @Test
    fun oneAsleepIsNeverHidden() {
        fun shown(asleep: Set<String>) = ChatLogic.buildChatListSections(
            agentSummaries = listOf(AgentConversationSummary(peer = "team:ann", lastAt = "2026-12-01T10:00:00Z")),
            groupSummaries = emptyList(),
            groups = emptyList(),
            cards = mapOf("team:ann" to AgentCard(id = "ann", namespace = "team", kind = "opencode")),
            hostLabels = emptyMap(),
            showOfflineAgents = false,
            asleep = asleep,
        )
        assertTrue(shown(emptySet()).isEmpty)
        assertFalse(shown(setOf("team:ann")).isEmpty)
    }
}
