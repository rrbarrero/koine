package dev.koine.android.data.proposals

import dev.koine.android.data.model.KoineJson
import dev.koine.android.data.model.Proposal
import dev.koine.android.data.model.ProposalChange
import dev.koine.android.data.model.ProposalItem
import dev.koine.android.data.model.ProposalSnapshot
import dev.koine.android.data.model.ProposalsOverview
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ProposalLogicTest {

    private fun encoded(change: ProposalChange): JsonObject =
        KoineJson.parseToJsonElement(
            KoineJson.encodeToString(ProposalChange.serializer(), change),
        ).jsonObject

    @Test
    fun changeOfKeepsOnlyKindAndTableFieldsForAllSevenKinds() {
        val items = listOf(
            ProposalItem(kind = "set_role", agent = "team:m-ann", role = "Leads"),
            ProposalItem(kind = "describe_group", group = "ops", description = "Deploys"),
            ProposalItem(
                kind = "create_group",
                group = "web",
                description = "Site",
                members = listOf("m-ann", "m-cid"),
            ),
            ProposalItem(kind = "rename_group", group = "web", shownName = "La web"),
            ProposalItem(kind = "add_members", group = "ops", members = listOf("m-cid")),
            ProposalItem(kind = "remove_members", group = "ops", members = listOf("m-bob")),
            ProposalItem(kind = "delete_group", group = "ops"),
        )

        items.forEach { item ->
            assertTrue(item.kind, ProposalLogic.isKnownKind(item.kind))
            val change = ProposalLogic.changeOf(item)
            assertTrue(change != null)
            val json = encoded(change!!)
            val keys = json.keys
            assertEquals(item.kind, json["kind"]?.jsonPrimitive?.content)
            assertFalse("before leaked for ${item.kind}", "before" in keys)
            assertFalse("now leaked for ${item.kind}", "now" in keys)
            assertFalse("others leaked for ${item.kind}", "others" in keys)
            assertFalse("out_of_date leaked for ${item.kind}", "out_of_date" in keys)
            assertEquals(
                when (item.kind) {
                    "set_role" -> setOf("kind", "agent", "role")
                    "describe_group" -> setOf("kind", "group", "description")
                    "create_group" -> setOf("kind", "group", "description", "members")
                    "rename_group" -> setOf("kind", "group", "shown_name")
                    "add_members", "remove_members" -> setOf("kind", "group", "members")
                    "delete_group" -> setOf("kind", "group")
                    else -> emptySet()
                },
                keys,
            )
        }

        assertEquals(
            "Leads",
            encoded(ProposalLogic.changeOf(items[0])!!)["role"]?.jsonPrimitive?.content,
        )
        assertEquals(
            "La web",
            encoded(ProposalLogic.changeOf(items[3])!!)["shown_name"]?.jsonPrimitive?.content,
        )
        assertEquals(
            listOf("m-ann", "m-cid"),
            ProposalLogic.changeOf(items[2])!!.members,
        )
    }

    @Test
    fun emptyTextsAreStillSentForRoleAndShownName() {
        val removeRole = ProposalLogic.changeOf(
            ProposalItem(kind = "set_role", agent = "team:m-ann", role = ""),
        )!!
        val roleJson = encoded(removeRole)
        assertTrue("role" in roleJson.keys)
        assertEquals("", roleJson["role"]?.jsonPrimitive?.content)

        val ownName = ProposalLogic.changeOf(
            ProposalItem(kind = "rename_group", group = "ops", shownName = ""),
        )!!
        val nameJson = encoded(ownName)
        assertTrue("shown_name" in nameJson.keys)
        assertEquals("", nameJson["shown_name"]?.jsonPrimitive?.content)
    }

    @Test
    fun unknownKindDoesNotBreakTheListAndCannotBeApproved() {
        val overview = KoineJson.decodeFromString<ProposalsOverview>(
            """
            {
              "open": [
                {
                  "id": "pr-00000001",
                  "agent": "team:m-ann",
                  "reason": "future",
                  "items": [
                    {
                      "kind": "promote_agent",
                      "agent": "m-ann",
                      "level": 3,
                      "before": {"level": 1},
                      "now": {"level": 1},
                      "others": false,
                      "out_of_date": false
                    }
                  ],
                  "created_at": "2026-12-30T10:00:00Z",
                  "expires_at": "2027-01-06T10:00:00Z",
                  "out_of_date": false,
                  "version": "v1"
                }
              ],
              "decided": [],
              "roles": []
            }
            """.trimIndent(),
        )

        val proposal = overview.open.single()
        assertEquals(1, proposal.items.size)
        assertEquals("promote_agent", proposal.items[0].kind)
        assertFalse(ProposalLogic.isKnownKind("promote_agent"))
        assertNull(ProposalLogic.changeOf(proposal.items[0]))
        assertFalse(ProposalLogic.canApproveAsIs(proposal))
        assertNull(ProposalLogic.changesOf(proposal.items))
        assertFalse(ProposalLogic.canApproveEdited(ProposalLogic.changesOf(proposal.items)))
    }

    @Test
    fun changesOfRefusesMixedKnownAndUnknownUntilUnknownIsRemoved() {
        val known = ProposalItem(kind = "set_role", agent = "team:m-bob", role = "Deploys")
        val unknown = ProposalItem(kind = "promote_agent", agent = "team:m-bob")

        val mixedChanges = ProposalLogic.changesOf(listOf(known, unknown))
        assertNull(mixedChanges)
        assertFalse(ProposalLogic.canApproveEdited(mixedChanges))

        val afterManualRemoval = ProposalLogic.changesOf(listOf(known))
        assertEquals(listOf(ProposalChange(kind = "set_role", agent = "team:m-bob", role = "Deploys")), afterManualRemoval)
        assertTrue(ProposalLogic.canApproveEdited(afterManualRemoval))
    }

    @Test
    fun canApproveAsIsChecksOutOfDateAndNowProblem() {
        val healthy = ProposalItem(
            kind = "set_role",
            agent = "team:m-bob",
            role = "Deploys",
            before = ProposalSnapshot(role = ""),
            now = ProposalSnapshot(role = ""),
        )
        val proposal = Proposal(
            id = "pr-00000001",
            agent = "team:m-ann",
            state = "open",
            reason = "busy",
            items = listOf(healthy),
            createdAt = "2026-12-30T10:00:00Z",
            expiresAt = "2027-01-06T10:00:00Z",
            outOfDate = false,
            version = "v1",
        )

        assertTrue(ProposalLogic.canApproveAsIs(proposal))
        assertTrue(ProposalLogic.canApproveAsIs(proposal.copy(items = listOf(healthy.copy(kind = "delete_group")))))
        assertFalse(ProposalLogic.canApproveAsIs(proposal.copy(items = emptyList())))
        assertFalse(ProposalLogic.canApproveAsIs(proposal.copy(outOfDate = true)))
        assertFalse(ProposalLogic.canApproveAsIs(proposal.copy(items = listOf(healthy.copy(outOfDate = true)))))
        assertFalse(
            ProposalLogic.canApproveAsIs(
                proposal.copy(
                    items = listOf(healthy.copy(now = ProposalSnapshot(problem = "the agent is gone"))),
                ),
            ),
        )
        assertFalse(
            ProposalLogic.canApproveAsIs(
                proposal.copy(items = listOf(healthy.copy(kind = "unknown_kind"))),
            ),
        )
        assertTrue(ProposalLogic.canApproveEdited(listOf(ProposalLogic.changeOf(healthy)!!)))
        assertFalse(ProposalLogic.canApproveEdited(emptyList()))
        assertFalse(
            ProposalLogic.canApproveEdited(listOf(ProposalChange(kind = "unknown_kind"))),
        )
    }

    @Test
    fun textLimitsAreCountedInUtf16Units() {
        assertEquals(1, ProposalLogic.utf16Length("á"))
        assertEquals(2, ProposalLogic.utf16Length("😀"))
        assertEquals(2, ProposalLogic.utf16Length(String(Character.toChars(0xE0100))))

        assertTrue(ProposalLogic.fitsChangeText("set_role", "a".repeat(1000)))
        assertFalse(ProposalLogic.fitsChangeText("set_role", "a".repeat(1001)))
        assertTrue(ProposalLogic.fitsChangeText("set_role", "  " + "a".repeat(1000) + "  "))
        assertTrue(ProposalLogic.fitsChangeText("set_role", "😀".repeat(500)))
        assertFalse(ProposalLogic.fitsChangeText("set_role", "😀".repeat(501)))

        assertTrue(ProposalLogic.fitsChangeText("describe_group", "a".repeat(4096)))
        assertFalse(ProposalLogic.fitsChangeText("describe_group", "a".repeat(4097)))
        assertTrue(ProposalLogic.fitsChangeText("create_group", "a".repeat(4096)))
        assertFalse(ProposalLogic.fitsChangeText("create_group", "😀".repeat(2049)))

        assertTrue(ProposalLogic.fitsChangeText("rename_group", "x".repeat(48)))
        assertFalse(ProposalLogic.fitsChangeText("rename_group", "x".repeat(49)))

        assertTrue(ProposalLogic.fitsChangeText("delete_group", "x".repeat(10_000)))
        assertNull(ProposalLogic.maxTextLength("delete_group"))
        assertNull(ProposalLogic.maxTextLength("unknown_kind"))

        assertTrue(ProposalLogic.fitsRejectReason("á".repeat(1000)))
        assertFalse(ProposalLogic.fitsRejectReason("á".repeat(1001)))
        assertTrue(ProposalLogic.fitsRejectReason("😀".repeat(500)))
        assertFalse(ProposalLogic.fitsRejectReason("😀".repeat(501)))
        assertTrue(ProposalLogic.fitsRejectReason("  " + "a".repeat(1000) + "  "))
    }

    @Test
    fun descriptionLimitsEnforceBothUtf16AndUtf8Bytes() {
        // 2-byte UTF-8 characters: 2048 chars = 4096 UTF-8 bytes (fits), 2049 = 4098 bytes (too large)
        assertEquals(4096, ProposalLogic.utf8ByteLength("á".repeat(2048)))
        assertTrue(ProposalLogic.fitsChangeText("describe_group", "á".repeat(2048)))
        assertFalse(ProposalLogic.fitsChangeText("describe_group", "á".repeat(2049)))
        assertTrue(ProposalLogic.fitsChangeText("create_group", "  " + "á".repeat(2048) + "  "))
        assertFalse(ProposalLogic.fitsChangeText("create_group", "á".repeat(4096)))

        // 3-byte UTF-8 characters: 1365 * 3 = 4095 bytes (fits), 1366 * 3 = 4098 bytes (too large)
        assertTrue(ProposalLogic.fitsChangeText("describe_group", "中".repeat(1365)))
        assertFalse(ProposalLogic.fitsChangeText("describe_group", "中".repeat(1366)))

        // 4-byte UTF-8 characters (2 UTF-16 code units each): 1024 * 4 = 4096 bytes (fits), 1025 = 4100 (too large)
        assertTrue(ProposalLogic.fitsChangeText("create_group", "😀".repeat(1024)))
        assertFalse(ProposalLogic.fitsChangeText("create_group", "😀".repeat(1025)))

        assertEquals(4096, ProposalLogic.maxTextUtf8Bytes("describe_group"))
        assertEquals(4096, ProposalLogic.maxTextUtf8Bytes("create_group"))
        assertNull(ProposalLogic.maxTextUtf8Bytes("set_role"))
        assertNull(ProposalLogic.maxTextUtf8Bytes("rename_group"))
    }

    @Test
    fun invisibleCharactersMatchThePanelRuleAndCodes() {
        assertFalse(ProposalLogic.isInvisible('\n'))
        assertFalse(ProposalLogic.isInvisible(' '))
        assertFalse(ProposalLogic.isInvisible('a'))
        assertFalse(ProposalLogic.isInvisible(0x1F600))
        assertTrue(ProposalLogic.isInvisible('\t'))
        assertTrue(ProposalLogic.isInvisible('\r'))
        assertTrue(ProposalLogic.isInvisible('\u200B'))
        assertTrue(ProposalLogic.isInvisible('\u00A0'))
        assertTrue(ProposalLogic.isInvisible('\uFE0F'))
        assertTrue(ProposalLogic.isInvisible(0xE0100))
        assertTrue(ProposalLogic.isInvisible('\uE000'))
        assertTrue(ProposalLogic.isInvisible('\u2028'))
        assertTrue(ProposalLogic.isInvisible('\u2029'))

        val supplement = String(Character.toChars(0xE0100))
        val text = "a\u200Bb\u00A0c$supplement\n"
        assertEquals(
            listOf(
                ProposalLogic.TextPiece.Plain("a"),
                ProposalLogic.TextPiece.Invisible("U+200B"),
                ProposalLogic.TextPiece.Plain("b"),
                ProposalLogic.TextPiece.Invisible("U+00A0"),
                ProposalLogic.TextPiece.Plain("c"),
                ProposalLogic.TextPiece.Invisible("U+E0100"),
                ProposalLogic.TextPiece.Plain("\n"),
            ),
            ProposalLogic.visiblePieces(text),
        )
        assertEquals(3, ProposalLogic.invisibleCount(text))
        assertEquals("abc\n", ProposalLogic.withoutInvisible(text))
        assertEquals(listOf("U+200B", "U+00A0", "U+E0100"), ProposalLogic.invisibleCodes(text))
        assertEquals("U+000B", ProposalLogic.charCode(0x0B))
        assertEquals("U+1F600", ProposalLogic.charCode(0x1F600))
    }

    @Test
    fun roleAndDescriptionInvisibleCharactersDoNotAffectUtf16Length() {
        val hidden = "Deploys\u200B.\nNever codes."
        assertEquals(22, ProposalLogic.utf16Length(hidden))
        assertEquals(1, ProposalLogic.invisibleCount(hidden))
        assertEquals("Deploys.\nNever codes.", ProposalLogic.withoutInvisible(hidden))
    }
}
