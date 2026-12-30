package dev.koine.android.ui.proposals

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import dev.koine.android.R
import dev.koine.android.data.model.RoleRecord
import dev.koine.android.data.proposals.ProposalLogic
import dev.koine.android.ui.theme.KoineTheme

@Composable
fun RoleEditorDialog(
    agentIdentity: String,
    agentDisplayName: String,
    currentRole: RoleRecord?,
    isSaving: Boolean,
    errorMessage: String?,
    onDismiss: () -> Unit,
    onSave: (role: String, notify: Boolean) -> Unit,
) {
    val colors = KoineTheme.colors
    val openedRole by rememberSaveable(agentIdentity) {
        mutableStateOf(currentRole?.role.orEmpty())
    }
    var roleText by rememberSaveable(agentIdentity) {
        mutableStateOf(currentRole?.role.orEmpty())
    }
    var notifyAgent by rememberSaveable(agentIdentity) { mutableStateOf(true) }
    val serverRoleChanged = currentRole?.role.orEmpty() != openedRole

    val trimmedLength = ProposalLogic.trimmedUtf16Length(roleText)
    val overLimit = !ProposalLogic.fitsChangeText("set_role", roleText)

    AlertDialog(
        onDismissRequest = { if (!isSaving) onDismiss() },
        title = {
            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(
                    text = stringResource(R.string.roles_sheet_title, agentDisplayName),
                    style = MaterialTheme.typography.titleLarge,
                )
                val updatedLabel = if (currentRole != null && currentRole.updatedAt.isNotBlank()) {
                    stringResource(
                        R.string.roles_last_changed,
                        formatProposalTime(currentRole.updatedAt),
                        currentRole.updatedBy.ifBlank { "-" },
                    )
                } else {
                    stringResource(R.string.roles_none_yet)
                }
                Text(
                    text = updatedLabel,
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.mutedForeground,
                )
            }
        },
        text = {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                if (!errorMessage.isNullOrBlank()) {
                    ProposalWarningBanner(
                        text = errorMessage,
                        isDanger = true,
                    )
                }

                if (serverRoleChanged) {
                    ProposalWarningBanner(
                        text = stringResource(R.string.roles_warn_changed_on_server),
                        modifier = Modifier.testTag("role_editor_server_changed_warn"),
                    )
                }

                if (currentRole != null && currentRole.role.isNotBlank()) {
                    Surface(
                        modifier = Modifier.fillMaxWidth(),
                        shape = RoundedCornerShape(10.dp),
                        color = colors.cardSubtle,
                        border = BorderStroke(1.dp, colors.border),
                    ) {
                        Column(
                            modifier = Modifier.padding(10.dp),
                            verticalArrangement = Arrangement.spacedBy(4.dp),
                        ) {
                            Text(
                                text = stringResource(R.string.proposals_state_now),
                                style = MaterialTheme.typography.labelSmall,
                                color = colors.mutedForeground,
                            )
                            ProposalPlainText(
                                text = currentRole.role,
                                style = MaterialTheme.typography.bodySmall,
                            )
                        }
                    }
                }

                OutlinedTextField(
                    value = roleText,
                    onValueChange = { roleText = it },
                    enabled = !isSaving,
                    modifier = Modifier
                        .fillMaxWidth()
                        .testTag("role_editor_input"),
                    label = { Text(stringResource(R.string.roles_field_label)) },
                    minLines = 3,
                    isError = overLimit,
                    shape = RoundedCornerShape(12.dp),
                    colors = OutlinedTextFieldDefaults.colors(
                        focusedBorderColor = colors.brand,
                        unfocusedBorderColor = colors.border,
                        focusedContainerColor = colors.card,
                        unfocusedContainerColor = colors.card,
                    ),
                )

                Text(
                    text = stringResource(
                        R.string.proposals_length_chars,
                        trimmedLength,
                        ProposalLogic.MAX_ROLE_UTF16,
                    ),
                    style = MaterialTheme.typography.labelSmall,
                    color = if (overLimit) colors.dangerInk else colors.mutedForeground,
                )

                InvisibleCharactersBanner(
                    text = roleText,
                    onRemoveInvisible = if (!isSaving) {
                        { roleText = ProposalLogic.withoutInvisible(roleText) }
                    } else {
                        null
                    },
                )

                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Checkbox(
                        checked = notifyAgent,
                        onCheckedChange = { notifyAgent = it },
                        enabled = !isSaving,
                        modifier = Modifier.testTag("role_editor_notify"),
                    )
                    Column(modifier = Modifier.weight(1f)) {
                        Text(
                            text = stringResource(R.string.roles_notify_label),
                            style = MaterialTheme.typography.bodyMedium,
                            color = MaterialTheme.colorScheme.onSurface,
                        )
                        Text(
                            text = stringResource(R.string.roles_notify_hint),
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.mutedForeground,
                        )
                    }
                }
            }
        },
        confirmButton = {
            Button(
                onClick = { onSave(roleText, notifyAgent) },
                enabled = !isSaving && !overLimit,
                modifier = Modifier.testTag("role_editor_save"),
                colors = ButtonDefaults.buttonColors(containerColor = colors.brand),
            ) {
                if (isSaving) {
                    CircularProgressIndicator(
                        modifier = Modifier.size(16.dp),
                        strokeWidth = 2.dp,
                        color = MaterialTheme.colorScheme.onPrimary,
                    )
                } else {
                    Text(stringResource(R.string.roles_action_save))
                }
            }
        },
        dismissButton = {
            TextButton(
                onClick = onDismiss,
                enabled = !isSaving,
            ) {
                Text(stringResource(R.string.action_cancel))
            }
        },
    )
}
