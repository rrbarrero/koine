package dev.koine.android.data.push

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class FcmPayloadParserTest {

    @Test
    fun parsesValidV1Payloads() {
        assertEquals(
            KoinePushEvent.Approval("apr-123"),
            FcmPayloadParser.parse(mapOf("v" to "1", "type" to "approval", "id" to "apr-123")),
        )
        assertEquals(
            KoinePushEvent.ApprovalResolved("apr-123"),
            FcmPayloadParser.parse(mapOf("v" to "1", "type" to "approval_resolved", "id" to "apr-123")),
        )
        assertEquals(
            KoinePushEvent.Message("msg-9"),
            FcmPayloadParser.parse(mapOf("v" to "1", "type" to "message", "id" to "msg-9")),
        )
        assertEquals(
            KoinePushEvent.Proposal("pr-00000001"),
            FcmPayloadParser.parse(mapOf("v" to "1", "type" to "proposal", "id" to "pr-00000001")),
        )
        assertEquals(
            KoinePushEvent.Waiting("w-1"),
            FcmPayloadParser.parse(mapOf("v" to "1", "type" to "waiting", "id" to "w-1")),
        )
        assertEquals(
            KoinePushEvent.WaitingResolved("w-1"),
            FcmPayloadParser.parse(mapOf("v" to "1", "type" to "waiting_resolved", "id" to "w-1")),
        )
        assertEquals(
            KoinePushEvent.Unanswered("un-1"),
            FcmPayloadParser.parse(mapOf("v" to "1", "type" to "unanswered", "id" to "un-1")),
        )
    }

    @Test
    fun ignoresUnknownVersionsTypesAndMissingIds() {
        assertNull(FcmPayloadParser.parse(mapOf("v" to "2", "type" to "approval", "id" to "1")))
        assertNull(FcmPayloadParser.parse(mapOf("v" to "1", "type" to "future_type", "id" to "1")))
        assertNull(FcmPayloadParser.parse(mapOf("v" to "1", "type" to "approval", "id" to "")))
        assertNull(FcmPayloadParser.parse(emptyMap()))
    }
}
