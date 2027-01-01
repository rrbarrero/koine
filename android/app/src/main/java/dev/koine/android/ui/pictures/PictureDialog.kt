package dev.koine.android.ui.pictures

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import dev.koine.android.R
import dev.koine.android.data.pictures.PictureLogic
import dev.koine.android.ui.components.canDraw
import dev.koine.android.ui.theme.KoineTheme

/** Chooses an agent's picture: one tap on those offered, or any emoji. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun PictureDialog(state: PicturesState, name: String, onSave: (String?) -> Unit, onCancel: () -> Unit) {
    val agent = state.choosing ?: return
    val chosen = state.pictures.chosen[agent]
    var written by rememberSaveable(agent) { mutableStateOf(chosen.orEmpty()) }
    val offered = remember { PictureLogic.OFFERED.filter(::canDraw) }
    AlertDialog(
        onDismissRequest = onCancel,
        containerColor = KoineTheme.colors.card,
        title = { Text(stringResource(R.string.picture_title, name)) },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                // Beside the field, where the keyboard does not hide it.
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                    OutlinedTextField(
                        value = written,
                        onValueChange = { written = it.take(32) },
                        enabled = !state.saving,
                        label = { Text(stringResource(R.string.picture_any)) },
                        singleLine = true,
                        isError = state.error != null,
                        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done),
                        keyboardActions = KeyboardActions(onDone = { if (written.isNotBlank()) onSave(written) }),
                        modifier = Modifier.weight(1f).testTag("picture_any"),
                    )
                    TextButton(
                        onClick = { onSave(written) },
                        enabled = !state.saving && written.isNotBlank(),
                        modifier = Modifier.testTag("picture_save"),
                    ) { Text(stringResource(R.string.picture_save)) }
                }
                state.error?.let { Text(it, color = KoineTheme.colors.dangerInk, style = MaterialTheme.typography.bodySmall) }
                FlowRow {
                    for (emoji in offered) {
                        val label = stringResource(R.string.picture_choose_cd, emoji)
                        Box(
                            Modifier
                                .size(48.dp)
                                .clip(RoundedCornerShape(12.dp))
                                .clickable(enabled = !state.saving, role = Role.Button) { onSave(emoji) }
                                .semantics { contentDescription = label }
                                .testTag("picture_$emoji"),
                            contentAlignment = Alignment.Center,
                        ) { Text(emoji, fontSize = with(LocalDensity.current) { 26.dp.toSp() }, modifier = Modifier.clearAndSetSemantics {}) }
                    }
                }
                if (chosen != null) {
                    TextButton(onClick = { onSave(null) }, enabled = !state.saving, modifier = Modifier.testTag("picture_own")) {
                        Text(stringResource(R.string.picture_own), color = KoineTheme.colors.mutedForeground, style = MaterialTheme.typography.labelLarge)
                    }
                }
            }
        },
        confirmButton = { TextButton(onClick = onCancel, enabled = !state.saving) { Text(stringResource(R.string.action_cancel)) } },
    )
}
