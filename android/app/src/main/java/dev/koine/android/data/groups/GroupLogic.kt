package dev.koine.android.data.groups

import java.nio.charset.StandardCharsets
import java.text.Normalizer
import java.util.Locale

enum class GroupNameValidationError {
    Empty,
    TooLong,
    InvalidCharacters,
}

data class GroupNameValidation(
    val isValid: Boolean,
    val error: GroupNameValidationError? = null,
    val suggestion: String? = null,
)

object GroupLogic {
    const val MAX_NAME_LENGTH = 32
    const val MAX_DESCRIPTION_BYTES = 4096
    val GROUP_NAME_REGEX = Regex("^[a-z0-9][a-z0-9_-]{0,31}$")

    fun isValidGroupName(name: String): Boolean = GROUP_NAME_REGEX.matches(name)

    fun validateGroupName(raw: String): GroupNameValidation {
        if (raw.isEmpty()) {
            return GroupNameValidation(isValid = false, error = GroupNameValidationError.Empty)
        }
        if (isValidGroupName(raw)) {
            return GroupNameValidation(isValid = true)
        }
        val error = if (raw.length > MAX_NAME_LENGTH && raw.all { it in 'a'..'z' || it in '0'..'9' || it == '_' || it == '-' } && (raw[0] in 'a'..'z' || raw[0] in '0'..'9')) {
            GroupNameValidationError.TooLong
        } else {
            GroupNameValidationError.InvalidCharacters
        }
        val suggestion = suggestGroupName(raw)?.takeIf { it != raw }
        return GroupNameValidation(
            isValid = false,
            error = error,
            suggestion = suggestion,
        )
    }

    fun suggestGroupName(raw: String): String? {
        val decomposed = Normalizer.normalize(raw.trim(), Normalizer.Form.NFD)
        val withoutDiacritics = decomposed.replace(Regex("\\p{InCombiningDiacriticalMarks}+"), "")
        val lower = withoutDiacritics.lowercase(Locale.ROOT)
        val replaced = lower
            .replace(Regex("[^a-z0-9_-]+"), "-")
            .replace(Regex("-{2,}"), "-")
            .trimStart('-', '_')
            .trimEnd('-')
            .take(MAX_NAME_LENGTH)
            .trimEnd('-')
        return replaced.takeIf { it.isNotEmpty() && isValidGroupName(it) }
    }

    fun descriptionUtf8Bytes(description: String): Int {
        return description.toByteArray(StandardCharsets.UTF_8).size
    }

    fun isValidDescription(description: String): Boolean {
        return descriptionUtf8Bytes(description) <= MAX_DESCRIPTION_BYTES
    }
}
