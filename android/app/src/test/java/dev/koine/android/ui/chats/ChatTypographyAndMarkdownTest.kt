package dev.koine.android.ui.chats

import androidx.compose.ui.unit.sp
import dev.koine.android.ui.theme.KoineCodeStyle
import dev.koine.android.ui.theme.KoineTypography
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class ChatTypographyAndMarkdownTest {

    @Test
    fun globalTypographyRemainsUnchanged() {
        assertEquals(14.sp, KoineTypography.bodyMedium.fontSize)
        assertEquals(20.sp, KoineTypography.bodyMedium.lineHeight)
        assertEquals(12.sp, KoineTypography.bodySmall.fontSize)
        assertEquals(17.sp, KoineTypography.bodySmall.lineHeight)
        assertEquals(11.sp, KoineTypography.labelSmall.fontSize)
        assertEquals(14.sp, KoineTypography.labelSmall.lineHeight)
        assertEquals(13.sp, KoineCodeStyle.fontSize)
        assertEquals(19.sp, KoineCodeStyle.lineHeight)
    }

    @Test
    fun chatTypographyMatchesV045SizesInSp() {
        // Conversation thread sizes
        assertEquals(16.sp, ChatTypography.messageBody.fontSize)
        assertEquals(22.sp, ChatTypography.messageBody.lineHeight)
        assertEquals(16.sp, ChatTypography.messageQuote.fontSize)
        assertEquals(22.sp, ChatTypography.messageQuote.lineHeight)
        assertEquals(20.sp, ChatTypography.heading1.fontSize)
        assertEquals(18.sp, ChatTypography.heading2.fontSize)
        assertEquals(16.sp, ChatTypography.heading3.fontSize)
        assertEquals(15.sp, ChatTypography.tableHeader.fontSize)
        assertEquals(15.sp, ChatTypography.tableCell.fontSize)
        assertEquals(14.sp, ChatTypography.codeBlock.fontSize)
        assertEquals(14.sp, ChatTypography.inlineCodeSize)
        assertEquals(13.sp, ChatTypography.senderName.fontSize)
        assertEquals(12.sp, ChatTypography.threadMeta.fontSize)
        assertEquals(12.sp, ChatTypography.threadBadge.fontSize)
        assertEquals(16.sp, ChatTypography.composerInput.fontSize)

        // Chat list sizes
        assertEquals(16.sp, ChatTypography.listTitle.fontSize)
        assertEquals(14.sp, ChatTypography.listPreview.fontSize)
        assertEquals(19.sp, ChatTypography.listPreview.lineHeight)
        assertEquals(12.sp, ChatTypography.listTime.fontSize)
        assertEquals(12.sp, ChatTypography.listTag.fontSize)
        assertEquals(12.sp, ChatTypography.listUnreadCount.fontSize)

        // Every size and lineHeight is explicitly in sp
        listOf(
            ChatTypography.messageBody,
            ChatTypography.messageQuote,
            ChatTypography.heading1,
            ChatTypography.heading2,
            ChatTypography.heading3,
            ChatTypography.tableHeader,
            ChatTypography.tableCell,
            ChatTypography.codeBlock,
            ChatTypography.senderName,
            ChatTypography.threadMeta,
            ChatTypography.threadBadge,
            ChatTypography.composerInput,
            ChatTypography.listTitle,
            ChatTypography.listPreview,
            ChatTypography.listTime,
            ChatTypography.listTag,
            ChatTypography.listUnreadCount,
        ).forEach { style ->
            assertTrue("fontSize must be sp: $style", style.fontSize.isSp)
            assertTrue("lineHeight must be sp: $style", style.lineHeight.isSp)
        }
        assertTrue(ChatTypography.inlineCodeSize.isSp)
    }

    @Test
    fun safeMarkdownParsesHeadingsListsQuotesCodeAndTables() {
        val md = """
            # Resumen
            ## Estado
            ### Detalle
            Todo listo en `koined`.
            - Punto uno
            1. Paso primero
            > Cita importante
            | Agente | Estado |
            | --- | :---: |
            | reef | En línea |
            | melon | Listo |
            ```bash
            cargo test
            ```
        """.trimIndent()

        val blocks = SafeMarkdownParser.parseBlocks(md)
        assertEquals(
            listOf(
                MarkdownBlock.Heading(1, "Resumen"),
                MarkdownBlock.Heading(2, "Estado"),
                MarkdownBlock.Heading(3, "Detalle"),
                MarkdownBlock.Paragraph("Todo listo en `koined`."),
                MarkdownBlock.BulletItem("Punto uno"),
                MarkdownBlock.NumberedItem("1.", "Paso primero"),
                MarkdownBlock.Quote("Cita importante"),
                MarkdownBlock.Table(
                    headers = listOf("Agente", "Estado"),
                    rows = listOf(
                        listOf("reef", "En línea"),
                        listOf("melon", "Listo"),
                    ),
                ),
                MarkdownBlock.CodeBlock("bash", "cargo test"),
            ),
            blocks,
        )
    }

    @Test
    fun tableTreatsEscapedPipesAsLiteralText() {
        val md = """
            | Comando \| Filtro | Salida |
            | --- | --- |
            | echo ok \| wc -l | 1 \| |
            | `a\|b` | C:\\|
            Esto tiene a \| b fuera de tabla.
        """.trimIndent()

        val blocks = SafeMarkdownParser.parseBlocks(md)
        assertEquals(
            listOf(
                MarkdownBlock.Table(
                    headers = listOf("Comando | Filtro", "Salida"),
                    rows = listOf(
                        listOf("echo ok | wc -l", "1 |"),
                        listOf("`a|b`", "C:\\"),
                    ),
                ),
                MarkdownBlock.Paragraph("Esto tiene a \\| b fuera de tabla."),
            ),
            blocks,
        )
    }

    @Test
    fun tableJoinsOverflowCellsIntoLastColumnWithoutLosingText() {
        val md = """
            | Campo | Valor |
            | --- | --- |
            | filtro | a|b |
            | tubería | uno | dos | tres |
        """.trimIndent()

        val blocks = SafeMarkdownParser.parseBlocks(md)
        assertEquals(
            listOf(
                MarkdownBlock.Table(
                    headers = listOf("Campo", "Valor"),
                    rows = listOf(
                        listOf("filtro", "a | b"),
                        listOf("tubería", "uno | dos | tres"),
                    ),
                ),
            ),
            blocks,
        )
    }
}
