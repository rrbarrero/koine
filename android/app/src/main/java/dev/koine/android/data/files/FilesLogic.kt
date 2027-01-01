package dev.koine.android.data.files

import dev.koine.android.data.model.ChatMessage
import dev.koine.android.data.model.MessageAttachment
import java.time.OffsetDateTime
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.time.format.FormatStyle
import java.util.Locale
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

/** A file the bus keeps, also those agents send each other. */
@Serializable
data class BusFile(
    val key: String,
    val name: String,
    val namespace: String = "",
    val from: String = "",
    /** None when it went to a [group], or to everyone. */
    val to: String? = null,
    val group: String? = null,
    val size: Long = 0,
    @SerialName("sent_at") val sentAt: String = "",
    @SerialName("expires_at") val expiresAt: String = "",
    /** The work of a task that is not over. */
    @SerialName("in_task") val inTask: Boolean = false,
) {
    val sender: String get() = "$namespace:$from"
    val recipient: String? get() = to?.let { "$namespace:$it" }
}

@Serializable
data class BusFilesResponse(val files: List<BusFile> = emptyList())

@Serializable
data class DeleteFilesRequest(val keys: List<String>)

@Serializable
data class DeleteFilesResponse(val deleted: Int = 0, val failed: List<String> = emptyList())

object FilesLogic {
    /** koined takes up to 1 MiB of keys at once. */
    const val KEYS_AT_ONCE = 500

    fun shown(files: List<BusFile>, agent: String?): List<BusFile> =
        if (agent == null) files else files.filter { it.sender == agent || it.recipient == agent }

    /**
     * The agents to choose from. The [chosen] one stays when its last file goes: the
     * button must not turn into deleting everyone else's.
     */
    fun agents(files: List<BusFile>, chosen: String?): List<String> =
        (files.flatMap { listOfNotNull(it.sender, it.recipient) } + listOfNotNull(chosen)).distinct()

    fun isOperator(identity: String): Boolean = identity.substringAfter(':') == "operator"

    /** What of [attachments] can be deleted, with what the bus says of it if it is in [known]. */
    fun toDelete(attachments: List<MessageAttachment>, known: List<BusFile>): List<BusFile> {
        val byKey = known.associateBy { it.key }
        return attachments.filter { it.available }.map { byKey[it.key] ?: BusFile(key = it.key, name = it.name, size = it.size) }
    }

    fun withoutFiles(messages: List<ChatMessage>, keys: Set<String>): List<ChatMessage> = messages.map { m ->
        if (m.attachments.none { it.key in keys }) m
        else m.copy(attachments = m.attachments.map { if (it.key in keys) it.copy(available = false) else it })
    }

    fun day(iso: String, zone: ZoneId = ZoneId.systemDefault(), locale: Locale = Locale.getDefault()): String =
        runCatching {
            OffsetDateTime.parse(iso).atZoneSameInstant(zone)
                .format(DateTimeFormatter.ofLocalizedDate(FormatStyle.MEDIUM).withLocale(locale))
        }.getOrDefault(iso)
}
