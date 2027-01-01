package dev.koine.android.ui.approvals

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.koine.android.R
import dev.koine.android.data.approvals.ApprovalKind
import dev.koine.android.data.approvals.ApprovalLogic
import dev.koine.android.data.approvals.QuestionChoice
import dev.koine.android.data.model.ApprovalItem
import dev.koine.android.data.model.ApprovalQuestion
import dev.koine.android.ui.chats.MarkdownBlockView
import dev.koine.android.ui.chats.SafeMarkdownParser
import dev.koine.android.ui.theme.KoineCodeSmallStyle
import dev.koine.android.ui.theme.KoineCodeStyle
import dev.koine.android.ui.theme.KoineTheme
import kotlinx.coroutines.delay

/**
 * A plan, a long command or the questions of an agent, whole. The buttons are
 * the last thing on the page, so approving comes after everything else.
 */
@Composable
fun ApprovalReviewScreen(
    item: ApprovalItem,
    agentName: String,
    machineLabel: String?,
    choices: Map<String, QuestionChoice>,
    isDeciding: Boolean,
    errorMessage: String?,
    onBack: () -> Unit,
    onApprove: () -> Unit,
    onDeny: (String?) -> Unit,
    onToggleOption: (ApprovalQuestion, String) -> Unit,
    onWriteAnswer: (ApprovalQuestion, String) -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = KoineTheme.colors
    val kind = ApprovalLogic.kindOf(item)
    var nowMs by remember { mutableLongStateOf(System.currentTimeMillis()) }
    var denying by remember(item.id) { mutableStateOf(false) }
    LaunchedEffect(item.id) {
        while (true) {
            nowMs = System.currentTimeMillis()
            delay(1_000L)
        }
    }
    val detail = item.detail?.takeIf { it.isNotEmpty() }
    val planBlocks = remember(detail, kind) {
        if (kind == ApprovalKind.Plan && detail != null) SafeMarkdownParser.parseBlocks(detail) else emptyList()
    }

    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.canvas)
            .imePadding()
            .testTag("approval_review_${item.id}"),
    ) {
        Surface(color = colors.card, shadowElevation = 1.dp) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .statusBarsPadding()
                    .padding(start = 4.dp, end = 14.dp, top = 6.dp, bottom = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                IconButton(onClick = onBack) {
                    Icon(
                        imageVector = Icons.AutoMirrored.Outlined.ArrowBack,
                        contentDescription = stringResource(R.string.approvals_review_back),
                    )
                }
                Column(modifier = Modifier.weight(1f)) {
                    Text(
                        text = approvalToolLabel(item),
                        style = MaterialTheme.typography.titleMedium,
                        color = MaterialTheme.colorScheme.onSurface,
                        modifier = Modifier.semantics { heading() },
                    )
                    Text(
                        text = listOfNotNull(agentName, machineLabel?.takeIf { it.isNotBlank() }).joinToString(" · "),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.mutedForeground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                Spacer(Modifier.width(8.dp))
                ApprovalClock(item, nowMs)
            }
        }

        LazyColumn(
            modifier = Modifier
                .weight(1f)
                .fillMaxWidth()
                .testTag("approval_review_list"),
            contentPadding = PaddingValues(horizontal = 18.dp, vertical = 18.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            when {
                detail == null -> Unit
                kind == ApprovalKind.Plan -> itemsIndexed(planBlocks, key = { i, _ -> "plan_$i" }) { _, block ->
                    MarkdownBlockView(
                        block = block,
                        textColor = MaterialTheme.colorScheme.onSurface,
                        isOnBrandSurface = false,
                        whole = true,
                    )
                }
                // A few lines per item, so that a very long text scrolls lightly.
                else -> itemsIndexed(detail.lines().chunked(40), key = { i, _ -> "detail_$i" }) { _, lines ->
                    Text(
                        text = lines.joinToString("\n"),
                        style = KoineCodeStyle,
                        color = colors.codeForeground,
                    )
                }
            }

            itemsIndexed(item.questions, key = { i, _ -> "question_$i" }) { index, question ->
                QuestionCard(
                    tag = "q$index",
                    question = question,
                    choice = choices[question.question] ?: QuestionChoice(),
                    enabled = !isDeciding,
                    onToggleOption = { onToggleOption(question, it) },
                    onWriteAnswer = { onWriteAnswer(question, it) },
                )
            }

            item(key = "actions") {
                ReviewActions(
                    item = item,
                    kind = kind,
                    isDeciding = isDeciding,
                    isExpired = computeRemainingSeconds(item.expiresAt, nowMs) == 0L,
                    isAnswered = ApprovalLogic.answers(item, choices) != null,
                    errorMessage = errorMessage,
                    onApprove = onApprove,
                    onDeny = { denying = true },
                )
            }
        }
    }

    if (denying) {
        DenyReasonDialog(
            otherPendingInOpenCode = 0,
            kind = kind,
            onDismiss = { denying = false },
            onConfirm = { reason ->
                denying = false
                onDeny(reason)
            },
        )
    }
}

@Composable
private fun QuestionCard(
    tag: String,
    question: ApprovalQuestion,
    choice: QuestionChoice,
    enabled: Boolean,
    onToggleOption: (String) -> Unit,
    onWriteAnswer: (String) -> Unit,
) {
    val colors = KoineTheme.colors
    Surface(
        modifier = Modifier.fillMaxWidth(),
        shape = RoundedCornerShape(18.dp),
        color = colors.card,
        border = BorderStroke(1.dp, colors.border),
    ) {
        Column(
            modifier = Modifier.padding(14.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(
                text = question.question,
                style = MaterialTheme.typography.titleMedium,
                color = MaterialTheme.colorScheme.onSurface,
                modifier = Modifier.semantics { heading() },
            )
            if (question.multiple) {
                Text(
                    text = stringResource(R.string.approvals_question_multiple),
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.mutedForeground,
                )
            }
            Column(
                modifier = if (question.multiple) Modifier else Modifier.selectableGroup(),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                question.options.forEachIndexed { index, option ->
                    val selected = option.label in choice.labels
                    val pick = if (question.multiple) {
                        Modifier.toggleable(
                            value = selected,
                            enabled = enabled,
                            role = Role.Checkbox,
                            onValueChange = { onToggleOption(option.label) },
                        )
                    } else {
                        Modifier.selectable(
                            selected = selected,
                            enabled = enabled,
                            role = Role.RadioButton,
                            onClick = { onToggleOption(option.label) },
                        )
                    }
                    Surface(
                        shape = RoundedCornerShape(12.dp),
                        color = if (selected) colors.brandSoft else colors.cardSubtle,
                        border = BorderStroke(1.dp, if (selected) colors.brand else colors.border),
                    ) {
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .then(pick)
                                .heightIn(min = 52.dp)
                                .padding(horizontal = 12.dp, vertical = 10.dp)
                                .testTag("${tag}_option_$index"),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(12.dp),
                        ) {
                            if (question.multiple) {
                                Checkbox(checked = selected, onCheckedChange = null, enabled = enabled)
                            } else {
                                RadioButton(selected = selected, onClick = null, enabled = enabled)
                            }
                            Column(
                                modifier = Modifier.weight(1f),
                                verticalArrangement = Arrangement.spacedBy(2.dp),
                            ) {
                                Text(
                                    text = option.label,
                                    style = MaterialTheme.typography.labelLarge,
                                    color = MaterialTheme.colorScheme.onSurface,
                                )
                                if (option.description.isNotBlank()) {
                                    Text(
                                        text = option.description,
                                        style = MaterialTheme.typography.bodySmall,
                                        color = colors.mutedForeground,
                                    )
                                }
                            }
                        }
                    }
                }
            }
            OutlinedTextField(
                value = choice.other,
                onValueChange = { onWriteAnswer(it.take(MAX_ANSWER_CHARS)) },
                label = { Text(stringResource(R.string.approvals_question_other)) },
                enabled = enabled,
                maxLines = 6,
                shape = RoundedCornerShape(12.dp),
                modifier = Modifier
                    .fillMaxWidth()
                    .testTag("${tag}_other"),
            )
        }
    }
}

@Composable
private fun ReviewActions(
    item: ApprovalItem,
    kind: ApprovalKind,
    isDeciding: Boolean,
    isExpired: Boolean,
    isAnswered: Boolean,
    errorMessage: String?,
    onApprove: () -> Unit,
    onDeny: () -> Unit,
) {
    val colors = KoineTheme.colors
    val haptic = LocalHapticFeedback.current
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .navigationBarsPadding()
            .padding(top = 10.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        if (item.cwd.isNotBlank()) {
            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(
                    text = stringResource(R.string.approvals_cwd_label),
                    style = MaterialTheme.typography.labelSmall,
                    color = colors.mutedForeground,
                )
                Text(text = item.cwd, style = KoineCodeSmallStyle, color = colors.mutedForeground)
            }
        }
        if (item.truncated) {
            WarningBox(
                title = stringResource(R.string.approvals_truncated_title),
                body = stringResource(R.string.approvals_truncated_body),
                isDanger = true,
            )
        }
        if (errorMessage != null) {
            WarningBox(title = null, body = errorMessage, isDanger = true)
        }
        // One over the other: with large text, side by side they would be cut.
        if (!item.truncated) {
            Button(
                onClick = {
                    haptic.performHapticFeedback(HapticFeedbackType.LongPress)
                    onApprove()
                },
                enabled = !isDeciding && !isExpired && isAnswered,
                shape = RoundedCornerShape(14.dp),
                colors = ButtonDefaults.buttonColors(
                    containerColor = colors.brand,
                    contentColor = MaterialTheme.colorScheme.onPrimary,
                ),
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = 52.dp)
                    .testTag("review_approve"),
            ) {
                if (isDeciding) {
                    CircularProgressIndicator(
                        modifier = Modifier.size(16.dp),
                        strokeWidth = 2.dp,
                        color = MaterialTheme.colorScheme.onPrimary,
                    )
                    Spacer(Modifier.width(8.dp))
                }
                Text(
                    text = stringResource(
                        when {
                            isDeciding -> R.string.approvals_deciding
                            kind == ApprovalKind.Question -> R.string.approvals_question_send
                            kind == ApprovalKind.Plan -> R.string.approvals_plan_approve
                            else -> R.string.approvals_approve
                        },
                    ),
                    style = MaterialTheme.typography.labelLarge,
                    textAlign = TextAlign.Center,
                )
            }
        }
        OutlinedButton(
            onClick = {
                haptic.performHapticFeedback(HapticFeedbackType.LongPress)
                onDeny()
            },
            enabled = !isDeciding,
            shape = RoundedCornerShape(14.dp),
            border = BorderStroke(1.dp, colors.dangerBorder),
            colors = ButtonDefaults.outlinedButtonColors(
                contentColor = colors.dangerInk,
                containerColor = colors.dangerSoft.copy(alpha = 0.45f),
            ),
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = 52.dp)
                .testTag("review_deny"),
        ) {
            Text(
                text = stringResource(denyLabel(kind)),
                style = MaterialTheme.typography.labelLarge,
                textAlign = TextAlign.Center,
            )
        }
        if (kind == ApprovalKind.Question && !isAnswered) {
            Text(
                text = stringResource(R.string.approvals_question_pending),
                style = MaterialTheme.typography.bodySmall,
                color = colors.mutedForeground,
            )
        }
        if (ApprovalLogic.waitsInTerminal(item)) {
            Text(
                text = stringResource(R.string.approvals_also_in_terminal),
                style = MaterialTheme.typography.bodySmall,
                color = colors.mutedForeground,
            )
        }
        Box(Modifier.size(4.dp))
    }
}

private const val MAX_ANSWER_CHARS = 1024
