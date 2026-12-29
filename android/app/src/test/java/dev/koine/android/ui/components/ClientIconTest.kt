package dev.koine.android.ui.components

import androidx.compose.ui.graphics.vector.PathNode
import androidx.compose.ui.graphics.vector.addPathNodes
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ClientIconTest {

    @Test
    fun resolvesAllKnownClientsToExpectedIconAndDisplayName() {
        assertEquals(ClientIconKind.Claude, resolveClientIconKind("claude"))
        assertEquals("Claude Code", ClientIconKind.Claude.displayName)

        assertEquals(ClientIconKind.Codex, resolveClientIconKind("codex"))
        assertEquals("Codex", ClientIconKind.Codex.displayName)

        assertEquals(ClientIconKind.Antigravity, resolveClientIconKind("antigravity"))
        assertEquals("Antigravity", ClientIconKind.Antigravity.displayName)

        assertEquals(ClientIconKind.OpenCode, resolveClientIconKind("opencode"))
        assertEquals("OpenCode", ClientIconKind.OpenCode.displayName)

        assertEquals(ClientIconKind.ZeroClaw, resolveClientIconKind("zeroclaw"))
        assertEquals("ZeroClaw", ClientIconKind.ZeroClaw.displayName)

        assertEquals(ClientIconKind.Generic, resolveClientIconKind("generic"))
        assertEquals("Generic MCP", ClientIconKind.Generic.displayName)
    }

    @Test
    fun resolvesUppercaseMixedCaseAndWhitespace() {
        assertEquals(ClientIconKind.Claude, resolveClientIconKind("CLAUDE"))
        assertEquals(ClientIconKind.Codex, resolveClientIconKind("  Codex  "))
        assertEquals(ClientIconKind.Antigravity, resolveClientIconKind("AntiGravity"))
        assertEquals(ClientIconKind.OpenCode, resolveClientIconKind("OpenCode"))
        assertEquals(ClientIconKind.ZeroClaw, resolveClientIconKind("ZEROCLAW"))
        assertEquals(ClientIconKind.Generic, resolveClientIconKind("GENERIC"))
    }

    @Test
    fun returnsNullForUnknownBlankOrNullClient() {
        assertNull(resolveClientIconKind(null))
        assertNull(resolveClientIconKind(""))
        assertNull(resolveClientIconKind("   "))
        assertNull(resolveClientIconKind("launcher"))
        assertNull(resolveClientIconKind("custom-client"))
        assertNull(resolveClientIconKind("claude-code"))
    }

    @Test
    fun allVectorPathsParseCleanlyAndRespectFillRule() {
        assertTrue(ClientIconKind.Claude.fillRuleEvenOdd)
        assertTrue(ClientIconKind.OpenCode.fillRuleEvenOdd)
        assertTrue(ClientIconKind.Generic.fillRuleEvenOdd)

        for (kind in ClientIconKind.entries) {
            assertTrue("paths must not be empty for $kind", kind.paths.isNotEmpty())
            for (path in kind.paths) {
                val nodes = addPathNodes(path)
                assertTrue("parsed nodes must not be empty for $kind", nodes.isNotEmpty())
            }
            val vector = kind.imageVector
            assertNotNull(vector)
            assertEquals(24f, vector.viewportWidth)
            assertEquals(24f, vector.viewportHeight)
        }
    }

    @Test
    fun allVectorPathEndpointsStayWithinViewportAndArcsParseCleanly() {
        for (kind in ClientIconKind.entries) {
            for (path in kind.paths) {
                var x = 0f
                var y = 0f
                var startX = 0f
                var startY = 0f
                for (node in addPathNodes(path)) {
                    when (node) {
                        is PathNode.MoveTo -> {
                            x = node.x; y = node.y; startX = x; startY = y
                        }
                        is PathNode.RelativeMoveTo -> {
                            x += node.dx; y += node.dy; startX = x; startY = y
                        }
                        is PathNode.LineTo -> {
                            x = node.x; y = node.y
                        }
                        is PathNode.RelativeLineTo -> {
                            x += node.dx; y += node.dy
                        }
                        is PathNode.HorizontalTo -> x = node.x
                        is PathNode.RelativeHorizontalTo -> x += node.dx
                        is PathNode.VerticalTo -> y = node.y
                        is PathNode.RelativeVerticalTo -> y += node.dy
                        is PathNode.CurveTo -> {
                            x = node.x3; y = node.y3
                        }
                        is PathNode.RelativeCurveTo -> {
                            x += node.dx3; y += node.dy3
                        }
                        is PathNode.ReflectiveCurveTo -> {
                            x = node.x2; y = node.y2
                        }
                        is PathNode.RelativeReflectiveCurveTo -> {
                            x += node.dx2; y += node.dy2
                        }
                        is PathNode.QuadTo -> {
                            x = node.x2; y = node.y2
                        }
                        is PathNode.RelativeQuadTo -> {
                            x += node.dx2; y += node.dy2
                        }
                        is PathNode.ReflectiveQuadTo -> {
                            x = node.x; y = node.y
                        }
                        is PathNode.RelativeReflectiveQuadTo -> {
                            x += node.dx; y += node.dy
                        }
                        is PathNode.ArcTo -> {
                            assertTrue(
                                "Arc radii out of range for $kind: (${node.horizontalEllipseRadius}, ${node.verticalEllipseRadius})",
                                node.horizontalEllipseRadius in 0.01f..24f && node.verticalEllipseRadius in 0.01f..24f,
                            )
                            x = node.arcStartX; y = node.arcStartY
                        }
                        is PathNode.RelativeArcTo -> {
                            assertTrue(
                                "Relative arc radii out of range for $kind: (${node.horizontalEllipseRadius}, ${node.verticalEllipseRadius})",
                                node.horizontalEllipseRadius in 0.01f..24f && node.verticalEllipseRadius in 0.01f..24f,
                            )
                            x += node.arcStartDx; y += node.arcStartDy
                        }
                        PathNode.Close -> {
                            x = startX; y = startY
                        }
                    }
                    assertTrue(
                        "Endpoint ($x, $y) outside 0..24 viewport for $kind after $node",
                        x in 0f..24f && y in 0f..24f,
                    )
                }
            }
        }
    }
}
