package dev.koine.android.data.proposals

import dev.koine.android.data.model.Proposal
import dev.koine.android.data.model.ProposalChange
import dev.koine.android.data.model.ProposalItem

/**
 * Pure helpers for proposals, roles and their texts, matching
 * `crates/koined/web/app.js`.
 */
object ProposalLogic {

    const val MAX_ROLE_UTF16 = 1000
    const val MAX_DESCRIPTION_UTF16 = 4096
    const val MAX_DESCRIPTION_UTF8_BYTES = 4096
    const val MAX_SHOWN_NAME_UTF16 = 48
    const val MAX_REJECT_REASON_UTF16 = 1000

    private val KNOWN_KINDS = setOf(
        "set_role",
        "describe_group",
        "create_group",
        "rename_group",
        "add_members",
        "remove_members",
        "delete_group",
        "add_norm",
        "reword_norm",
        "remove_norm",
    )

    fun isKnownKind(kind: String): Boolean = kind in KNOWN_KINDS

    /**
     * Whether the proposal may be approved as it stands: not out of date,
     * with no item blocked by `now.problem`, and every kind understood.
     */
    fun canApproveAsIs(proposal: Proposal): Boolean {
        if (proposal.items.isEmpty() || proposal.outOfDate) return false
        return proposal.items.all { item ->
            isKnownKind(item.kind) &&
                !item.outOfDate &&
                itemProblem(item) == null
        }
    }

    fun itemProblem(item: ProposalItem): String? =
        item.now.problem?.takeIf { it.isNotBlank() }

    /**
     * The change as the operator may send it in `changes`: only `kind` and
     * the fields of the contract table, without `before`, `now`, `others`
     * or `out_of_date`. Returns null for an unknown kind.
     */
    fun changeOf(item: ProposalItem): ProposalChange? = when (item.kind) {
        "set_role" -> ProposalChange(
            kind = item.kind,
            agent = item.agent,
            role = item.role,
        )
        "describe_group" -> ProposalChange(
            kind = item.kind,
            group = item.group,
            description = item.description,
        )
        "create_group" -> ProposalChange(
            kind = item.kind,
            group = item.group,
            description = item.description,
            members = item.members,
        )
        "rename_group" -> ProposalChange(
            kind = item.kind,
            group = item.group,
            shownName = item.shownName,
        )
        "add_members", "remove_members" -> ProposalChange(
            kind = item.kind,
            group = item.group,
            members = item.members,
        )
        "delete_group" -> ProposalChange(
            kind = item.kind,
            group = item.group,
        )
        "add_norm" -> ProposalChange(
            kind = item.kind,
            group = item.group,
            text = item.text,
        )
        "reword_norm" -> ProposalChange(
            kind = item.kind,
            group = item.group,
            norm = item.norm,
            text = item.text,
        )
        "remove_norm" -> ProposalChange(
            kind = item.kind,
            group = item.group,
            norm = item.norm,
        )
        else -> null
    }

    /**
     * Converts every item to a [ProposalChange]. Returns `null` if any item has
     * an unknown kind, so unknown kinds are never silently dropped when
     * approving an edited proposal; the operator must remove them explicitly.
     */
    fun changesOf(items: List<ProposalItem>): List<ProposalChange>? {
        val out = ArrayList<ProposalChange>(items.size)
        for (item in items) {
            val change = changeOf(item) ?: return null
            out.add(change)
        }
        return out
    }

    fun canApproveEdited(changes: List<ProposalChange>?): Boolean =
        !changes.isNullOrEmpty() && changes.all { isKnownKind(it.kind) }

    // ----- texts and limits (UTF-16 units + UTF-8 bytes for descriptions) -----

    fun utf16Length(text: String): Int = text.length

    fun trimmedUtf16Length(text: String): Int = text.trim().length

    fun utf8ByteLength(text: String): Int = text.toByteArray(Charsets.UTF_8).size

    fun trimmedUtf8ByteLength(text: String): Int = text.trim().toByteArray(Charsets.UTF_8).size

    fun fitsUtf16(text: String, max: Int): Boolean = text.length <= max

    fun fitsTrimmedUtf16(text: String, max: Int): Boolean = text.trim().length <= max

    fun fitsTrimmedUtf8Bytes(text: String, maxBytes: Int): Boolean =
        trimmedUtf8ByteLength(text) <= maxBytes

    fun maxTextLength(kind: String): Int? = when (kind) {
        "set_role" -> MAX_ROLE_UTF16
        "describe_group", "create_group" -> MAX_DESCRIPTION_UTF16
        "rename_group" -> MAX_SHOWN_NAME_UTF16
        else -> null
    }

    fun maxTextUtf8Bytes(kind: String): Int? = when (kind) {
        "describe_group", "create_group" -> MAX_DESCRIPTION_UTF8_BYTES
        else -> null
    }

    fun fitsChangeText(kind: String, text: String): Boolean {
        val maxUtf16 = maxTextLength(kind) ?: return true
        if (!fitsTrimmedUtf16(text, maxUtf16)) return false
        val maxUtf8 = maxTextUtf8Bytes(kind)
        if (maxUtf8 != null && !fitsTrimmedUtf8Bytes(text, maxUtf8)) return false
        return true
    }

    fun fitsRejectReason(reason: String): Boolean =
        fitsTrimmedUtf16(reason, MAX_REJECT_REASON_UTF16)

    // ----- invisible characters, as isInvisible in the panel -----

    /**
     * Mirrors the panel regex
     * `[\p{Cc}\p{Cf}\p{Co}\p{Cn}\p{Zl}\p{Zp}...]`, with newline exempt.
     */
    fun isInvisible(codePoint: Int): Boolean {
        if (codePoint == '\n'.code) return false
        if (EXTRA_INVISIBLE_RANGES.any { codePoint in it }) return true
        return when (Character.getType(codePoint)) {
            Character.CONTROL.toInt(),
            Character.FORMAT.toInt(),
            Character.PRIVATE_USE.toInt(),
            Character.UNASSIGNED.toInt(),
            Character.LINE_SEPARATOR.toInt(),
            Character.PARAGRAPH_SEPARATOR.toInt() -> true
            else -> false
        }
    }

    fun isInvisible(ch: Char): Boolean = isInvisible(ch.code)

    fun charCode(codePoint: Int): String =
        "U+${codePoint.toString(16).uppercase().padStart(4, '0')}"

    sealed interface TextPiece {
        data class Plain(val text: String) : TextPiece
        data class Invisible(val code: String) : TextPiece
    }

    /**
     * `text` as pieces: plain strings, and an invisible piece with its code
     * for each character that cannot be seen. Nothing is cut or hidden.
     */
    fun visiblePieces(text: String): List<TextPiece> {
        val out = mutableListOf<TextPiece>()
        var i = 0
        while (i < text.length) {
            val codePoint = text.codePointAt(i)
            val count = Character.charCount(codePoint)
            if (isInvisible(codePoint)) {
                out.add(TextPiece.Invisible(charCode(codePoint)))
            } else {
                val piece = text.substring(i, i + count)
                val last = out.lastOrNull()
                if (last is TextPiece.Plain) {
                    out[out.lastIndex] = TextPiece.Plain(last.text + piece)
                } else {
                    out.add(TextPiece.Plain(piece))
                }
            }
            i += count
        }
        return out
    }

    fun invisibleCount(text: String): Int {
        var count = 0
        var i = 0
        while (i < text.length) {
            val codePoint = text.codePointAt(i)
            if (isInvisible(codePoint)) count++
            i += Character.charCount(codePoint)
        }
        return count
    }

    fun withoutInvisible(text: String): String {
        val out = StringBuilder(text.length)
        var i = 0
        while (i < text.length) {
            val codePoint = text.codePointAt(i)
            val count = Character.charCount(codePoint)
            if (!isInvisible(codePoint)) {
                out.append(text, i, i + count)
            }
            i += count
        }
        return out.toString()
    }

    fun invisibleCodes(text: String): List<String> {
        val out = mutableListOf<String>()
        var i = 0
        while (i < text.length) {
            val codePoint = text.codePointAt(i)
            if (isInvisible(codePoint)) {
                val code = charCode(codePoint)
                if (code !in out) out.add(code)
            }
            i += Character.charCount(codePoint)
        }
        return out
    }

    private val EXTRA_INVISIBLE_RANGES = listOf(
        0x00A0..0x00A0,
        0x115F..0x1160,
        0x1680..0x1680,
        0x2000..0x200A,
        0x202F..0x202F,
        0x205F..0x205F,
        0x2800..0x2800,
        0x3000..0x3000,
        0x3164..0x3164,
        0xFFA0..0xFFA0,
        0xFE00..0xFE0F,
        0xE0100..0xE01EF,
    )
}
