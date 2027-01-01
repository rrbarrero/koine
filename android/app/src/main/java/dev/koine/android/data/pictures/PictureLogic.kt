package dev.koine.android.data.pictures

import kotlinx.serialization.Serializable

/** The picture of each word agents are called by, and those chosen, by agent (contract 5.6). */
@Serializable
data class Pictures(
    val words: Map<String, String> = emptyMap(),
    val chosen: Map<String, String> = emptyMap(),
)

@Serializable
data class ChosenPicture(val emoji: String? = null)

/** What tells an agent at a glance, the same as in the panel (`avatar` in `app.js`). */
object PictureLogic {

    /** A few to choose from in one tap: the panel's. */
    val OFFERED: List<String> =
        ("🦊 🐼 🐸 🦉 🐙 🦄 🐝 🐢 🦖 🐧 🚀 🛰️ 🤖 🧭 🔧 🧪 📚 🎯 🔥 ⚡ 🌵 🍄 🌈 🌙 🍕 🍩 🎲 🎧 🏴‍☠️ 🥷 🕵️ 🧙 🛡️ 🔑 💎 🏰").split(" ")

    /** FNV-1a, with its bits mixed: near ids get nothing alike. */
    fun hash(text: String): Long {
        var h = 0x811c9dc5u
        for (b in text.encodeToByteArray()) h = (h xor b.toUByte().toUInt()) * 0x01000193u
        h = h xor (h shr 13)
        h *= 0x5bd1e995u
        return (h xor (h shr 15)).toLong()
    }

    /** Which of the 15 squares of the left half and the middle are drawn. */
    fun cells(id: String): Int {
        val bits = (hash(id) and 0x7fff).toInt()
        return if (bits.countOneBits() < 5) bits.inv() and 0x7fff else bits
    }

    /** Every square drawn, as column and row, with the mirrored ones. */
    fun squares(id: String): List<Pair<Int, Int>> {
        val cells = cells(id)
        return (0 until 15).filter { cells shr it and 1 == 1 }.flatMap {
            val column = it / 5
            val row = it % 5
            if (column < 2) listOf(column to row, 4 - column to row) else listOf(column to row)
        }
    }

    fun hue(id: String): Float = (hash("$id#") % 360).toFloat()

    fun emoji(pictures: Pictures, id: String, name: String): String? =
        pictures.chosen[id] ?: pictures.words[name.lowercase().trimEnd { it in '0'..'9' }]
}
