package dev.koine.android.ui.chats

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.os.Build
import android.widget.Toast
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material.icons.filled.Star
import androidx.compose.material.icons.outlined.ContentCopy
import androidx.compose.material.icons.outlined.Delete
import androidx.compose.material.icons.outlined.DoneAll
import androidx.compose.material.icons.outlined.Gavel
import androidx.compose.material.icons.outlined.SelectAll
import androidx.compose.material.icons.outlined.StarOutline
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.composed
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.window.DialogWindowProvider
import androidx.core.view.WindowCompat
import dev.koine.android.R
import dev.koine.android.data.model.ChatMessage
import dev.koine.android.data.norms.NormLogic
import dev.koine.android.ui.files.LocalDeleteFiles
import dev.koine.android.ui.norms.LocalNormActions
import dev.koine.android.ui.theme.KoineTheme

/** Puts [text] on the clipboard as it was written. From Android 13 the system says so itself. */
internal fun copyMessageText(context: Context, text: String) {
    val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
    clipboard.setPrimaryClip(ClipData.newPlainText("koine-message", text))
    if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) {
        Toast.makeText(context, context.getString(R.string.approvals_copied), Toast.LENGTH_SHORT).show()
    }
}

/**
 * A long press on anything inside, links included: they would open when the finger is lifted.
 * It looks before they do and takes the touch only once it is long; taps and drags go on to them.
 */
internal fun Modifier.onLongPressAnywhere(action: (Offset) -> Unit): Modifier = composed {
    val current by rememberUpdatedState(action)
    pointerInput(Unit) {
        awaitEachGesture {
            val down = awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)
            val ended = withTimeoutOrNull(viewConfiguration.longPressTimeoutMillis) {
                do {
                    val event = awaitPointerEvent(PointerEventPass.Initial)
                    val finger = event.changes.singleOrNull()
                } while (
                    finger != null && finger.pressed &&
                    (finger.position - down.position).getDistance() <= viewConfiguration.touchSlop
                )
                true
            }
            if (ended == null) {
                current(down.position)
                do {
                    val event = awaitPointerEvent(PointerEventPass.Initial)
                    event.changes.forEach { it.consume() }
                } while (event.changes.any { it.pressed })
            }
        }
    }
}

/** What can be done with a message: the same from its button and from a long press. */
@Composable
internal fun MessageActionsMenu(
    expanded: Boolean,
    message: ChatMessage,
    onDismiss: () -> Unit,
    onCopy: () -> Unit,
    onSelect: () -> Unit,
    onToggleStar: () -> Unit,
    onPutQuestionAway: (() -> Unit)? = null,
) {
    val colors = KoineTheme.colors
    DropdownMenu(expanded = expanded, onDismissRequest = onDismiss) {
        @Composable
        fun entry(label: Int, icon: ImageVector, tag: String, starred: Boolean = false, action: () -> Unit) {
            DropdownMenuItem(
                text = { Text(stringResource(label)) },
                leadingIcon = {
                    Icon(
                        imageVector = icon,
                        contentDescription = null,
                        tint = if (starred) colors.amber else colors.mutedForeground,
                        modifier = Modifier.size(18.dp),
                    )
                },
                onClick = {
                    onDismiss()
                    action()
                },
                modifier = Modifier.testTag(tag),
            )
        }
        if (message.text.isNotBlank()) {
            entry(R.string.message_copy, Icons.Outlined.ContentCopy, "msg_copy", action = onCopy)
            entry(R.string.message_select, Icons.Outlined.SelectAll, "msg_select", action = onSelect)
        }
        val norms = LocalNormActions.current
        val normGroups = if (expanded && message.text.isNotBlank()) norms.groupsFor(message) else emptyList()
        if (normGroups.isNotEmpty()) {
            entry(R.string.norms_save_message, Icons.Outlined.Gavel, "msg_save_norm") {
                norms.onOpen(NormLogic.draftFrom(message, normGroups))
            }
        }
        if (message.question && onPutQuestionAway != null) {
            entry(R.string.question_put_away, Icons.Outlined.DoneAll, "msg_question_away", action = onPutQuestionAway)
        }
        entry(
            if (message.isStarred) R.string.starred_unstar_action else R.string.starred_star_action,
            if (message.isStarred) Icons.Filled.Star else Icons.Outlined.StarOutline,
            "msg_star_toggle",
            starred = message.isStarred,
            action = onToggleStar,
        )
        val deleteFiles = LocalDeleteFiles.current
        val kept = message.attachments.filter { it.available }
        if (deleteFiles != null && kept.isNotEmpty()) {
            DropdownMenuItem(
                text = { Text(pluralStringResource(R.plurals.files_delete_menu, kept.size, kept.size), color = colors.danger) },
                leadingIcon = { Icon(Icons.Outlined.Delete, null, tint = colors.danger, modifier = Modifier.size(18.dp)) },
                onClick = {
                    onDismiss()
                    deleteFiles(kept)
                },
                modifier = Modifier.testTag("msg_delete_files"),
            )
        }
    }
}

/** The message as it was written, over the whole screen, to take only a part of it. */
@Composable
internal fun SelectMessageTextDialog(text: String, onDismiss: () -> Unit) {
    val colors = KoineTheme.colors
    val context = LocalContext.current
    Dialog(
        onDismissRequest = onDismiss,
        properties = DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false),
    ) {
        // A dialog has its own window, whose bar icons would be white on white.
        val view = LocalView.current
        val lightBars = colors.card.luminance() > 0.5f
        SideEffect {
            (view.parent as? DialogWindowProvider)?.window?.let { window ->
                WindowCompat.getInsetsController(window, view).run {
                    isAppearanceLightStatusBars = lightBars
                    isAppearanceLightNavigationBars = lightBars
                }
            }
        }
        Column(
            modifier = Modifier
                .fillMaxSize()
                .background(colors.card)
                .statusBarsPadding()
                .navigationBarsPadding(),
        ) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 4.dp, vertical = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                IconButton(onClick = onDismiss) {
                    Icon(
                        imageVector = Icons.AutoMirrored.Outlined.ArrowBack,
                        contentDescription = stringResource(R.string.chats_back_cd),
                        tint = MaterialTheme.colorScheme.onSurface,
                    )
                }
                Text(
                    text = stringResource(R.string.message_select),
                    style = MaterialTheme.typography.titleMedium,
                    color = MaterialTheme.colorScheme.onSurface,
                    modifier = Modifier.weight(1f),
                )
                IconButton(onClick = { copyMessageText(context, text) }) {
                    Icon(
                        imageVector = Icons.Outlined.ContentCopy,
                        contentDescription = stringResource(R.string.message_copy),
                        tint = colors.mutedForeground,
                    )
                }
            }
            SelectionContainer(
                modifier = Modifier
                    .weight(1f)
                    .fillMaxWidth()
                    .verticalScroll(rememberScrollState()),
            ) {
                Text(
                    text = text,
                    style = ChatTypography.messageBody,
                    color = MaterialTheme.colorScheme.onSurface,
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 18.dp, vertical = 12.dp)
                        .testTag("msg_select_text"),
                )
            }
        }
    }
}
