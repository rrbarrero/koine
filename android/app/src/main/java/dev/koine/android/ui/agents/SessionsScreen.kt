package dev.koine.android.ui.agents

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material.icons.outlined.ChatBubbleOutline
import androidx.compose.material.icons.outlined.CheckCircle
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Computer
import androidx.compose.material.icons.outlined.ErrorOutline
import androidx.compose.material.icons.outlined.Folder
import androidx.compose.material.icons.outlined.PlayArrow
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material.icons.outlined.Search
import androidx.compose.material.icons.outlined.Terminal
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.FilterChip
import androidx.compose.material3.FilterChipDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.koine.android.R
import dev.koine.android.data.launch.FrequentLogic
import dev.koine.android.data.launch.LaunchLogic
import dev.koine.android.data.launch.SessionPrefill
import dev.koine.android.data.launch.SessionOpenStatus
import dev.koine.android.data.model.ChatTarget
import dev.koine.android.data.model.LauncherInfo
import dev.koine.android.data.model.LauncherSession
import dev.koine.android.ui.components.ClientIcon
import dev.koine.android.ui.components.resolveClientIconKind
import dev.koine.android.ui.theme.KoineCodeSmallStyle
import dev.koine.android.ui.theme.KoineTheme

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun SessionsScreen(
    launchers: List<LauncherInfo>,
    hostLabels: Map<String, String>,
    isLoading: Boolean,
    isSubmitting: Boolean,
    errorMessage: String?,
    openStatus: SessionOpenStatus?,
    onBack: () -> Unit,
    onRefresh: () -> Unit,
    onStartSession: (launcherId: String, client: String, project: String, firstMessage: String?) -> Unit,
    onOpenChat: (ChatTarget.Agent) -> Unit,
    onDismissStatus: () -> Unit,
    modifier: Modifier = Modifier,
    prefill: SessionPrefill? = null,
    onOpenTerminal: (launcherId: String, session: String) -> Unit = { _, _ -> },
) {
    val colors = KoineTheme.colors
    val sortedLaunchers = remember(launchers, hostLabels, prefill) {
        FrequentLogic.offering(launchers, prefill).sortedBy { LaunchLogic.machineLabel(it, hostLabels).lowercase() }
    }

    var selectedLauncherId by rememberSaveable { mutableStateOf(prefill?.launcher) }
    var selectedClient by rememberSaveable { mutableStateOf(prefill?.client) }
    var selectedProject by rememberSaveable { mutableStateOf(prefill?.project) }
    var projectQuery by rememberSaveable { mutableStateOf("") }
    var firstMessage by rememberSaveable { mutableStateOf("") }

    LaunchedEffect(sortedLaunchers, hostLabels) {
        // Not known yet: what the form came with must outlive that.
        if (sortedLaunchers.isEmpty()) return@LaunchedEffect
        val nextLauncherId = LaunchLogic.reconcileSelectedLauncher(selectedLauncherId, sortedLaunchers, hostLabels)
        if (nextLauncherId != selectedLauncherId) {
            selectedLauncherId = nextLauncherId
            projectQuery = ""
        }
        val launcher = sortedLaunchers.firstOrNull { it.id == nextLauncherId }
        selectedClient = LaunchLogic.reconcileSelection(selectedClient, launcher?.clients.orEmpty())
        selectedProject = LaunchLogic.reconcileSelection(selectedProject, launcher?.projects.orEmpty())
    }

    val activeLauncher = sortedLaunchers.firstOrNull { it.id == selectedLauncherId }
    val filteredProjects = remember(activeLauncher?.projects, projectQuery) {
        LaunchLogic.filterProjects(activeLauncher?.projects.orEmpty(), projectQuery)
    }

    val canSubmit = !isSubmitting &&
        openStatus !is SessionOpenStatus.Opening &&
        activeLauncher != null &&
        !selectedClient.isNullOrBlank() &&
        !selectedProject.isNullOrBlank()

    Scaffold(
        modifier = modifier.fillMaxSize(),
        containerColor = colors.canvas,
        topBar = {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .background(colors.card)
                    .statusBarsPadding(),
            ) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 8.dp, vertical = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    IconButton(onClick = onBack) {
                        Icon(
                            imageVector = Icons.AutoMirrored.Outlined.ArrowBack,
                            contentDescription = stringResource(R.string.action_back),
                        )
                    }
                    Text(
                        text = stringResource(R.string.sessions_title),
                        style = MaterialTheme.typography.titleLarge,
                        color = MaterialTheme.colorScheme.onSurface,
                        modifier = Modifier.weight(1f),
                    )
                    IconButton(onClick = onRefresh, enabled = !isLoading) {
                        Icon(
                            imageVector = Icons.Outlined.Refresh,
                            contentDescription = stringResource(R.string.chats_refresh_cd),
                            tint = colors.mutedForeground,
                        )
                    }
                }
                HorizontalDivider(color = colors.border)
            }
        },
    ) { innerPadding ->
        LazyColumn(
            modifier = Modifier
                .fillMaxSize()
                .padding(innerPadding),
            contentPadding = PaddingValues(horizontal = 16.dp, vertical = 14.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            if (!errorMessage.isNullOrBlank()) {
                item(key = "sessions_error") {
                    Surface(
                        modifier = Modifier.fillMaxWidth(),
                        shape = RoundedCornerShape(14.dp),
                        color = colors.dangerSoft,
                        border = BorderStroke(1.dp, colors.danger.copy(alpha = 0.35f)),
                    ) {
                        Row(
                            modifier = Modifier.padding(12.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            Icon(
                                imageVector = Icons.Outlined.ErrorOutline,
                                contentDescription = null,
                                tint = colors.danger,
                                modifier = Modifier.size(18.dp),
                            )
                            Text(
                                text = errorMessage,
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.danger,
                                modifier = Modifier.weight(1f),
                            )
                        }
                    }
                }
            }

            if (openStatus != null) {
                item(key = "sessions_open_status") {
                    SessionOpenStatusCard(
                        status = openStatus,
                        onOpenChat = onOpenChat,
                        onDismiss = onDismissStatus,
                    )
                }
            }

            if (isLoading && sortedLaunchers.isEmpty()) {
                item(key = "sessions_loading") {
                    Box(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(vertical = 32.dp),
                        contentAlignment = Alignment.Center,
                    ) {
                        CircularProgressIndicator(color = colors.brand)
                    }
                }
            } else if (sortedLaunchers.isEmpty()) {
                item(key = "sessions_empty") {
                    Surface(
                        modifier = Modifier.fillMaxWidth(),
                        shape = RoundedCornerShape(20.dp),
                        color = colors.card,
                        border = BorderStroke(1.dp, colors.border),
                    ) {
                        Column(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(horizontal = 24.dp, vertical = 36.dp),
                            horizontalAlignment = Alignment.CenterHorizontally,
                            verticalArrangement = Arrangement.spacedBy(10.dp),
                        ) {
                            Icon(
                                imageVector = Icons.Outlined.Terminal,
                                contentDescription = null,
                                tint = colors.mutedForeground,
                                modifier = Modifier.size(36.dp),
                            )
                            Text(
                                text = stringResource(R.string.sessions_no_launchers_title),
                                style = MaterialTheme.typography.titleMedium,
                                color = MaterialTheme.colorScheme.onSurface,
                                textAlign = TextAlign.Center,
                            )
                            Text(
                                text = stringResource(R.string.sessions_no_launchers_body),
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.mutedForeground,
                                textAlign = TextAlign.Center,
                            )
                        }
                    }
                }
            } else if (activeLauncher != null) {
                // Machine picker
                item(key = "sessions_machine_picker") {
                    Surface(
                        modifier = Modifier.fillMaxWidth(),
                        shape = RoundedCornerShape(16.dp),
                        color = colors.card,
                        border = BorderStroke(1.dp, colors.border),
                    ) {
                        Column(
                            modifier = Modifier.padding(14.dp),
                            verticalArrangement = Arrangement.spacedBy(12.dp),
                        ) {
                            Text(
                                text = stringResource(R.string.sessions_machine_label),
                                style = MaterialTheme.typography.labelLarge,
                                color = MaterialTheme.colorScheme.onSurface,
                            )
                            FlowRow(
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                                verticalArrangement = Arrangement.spacedBy(6.dp),
                            ) {
                                for (launcher in sortedLaunchers) {
                                    val label = LaunchLogic.machineLabel(launcher, hostLabels)
                                    val selected = launcher.id == activeLauncher.id
                                    FilterChip(
                                        selected = selected,
                                        onClick = {
                                            if (!selected) {
                                                selectedLauncherId = launcher.id
                                                selectedClient = LaunchLogic.reconcileSelection(selectedClient, launcher.clients)
                                                selectedProject = LaunchLogic.reconcileSelection(null, launcher.projects)
                                                projectQuery = ""
                                            }
                                        },
                                        leadingIcon = {
                                            Icon(
                                                imageVector = Icons.Outlined.Computer,
                                                contentDescription = null,
                                                modifier = Modifier.size(16.dp),
                                            )
                                        },
                                        label = { Text(label) },
                                        colors = FilterChipDefaults.filterChipColors(
                                            selectedContainerColor = colors.brandSoft,
                                            selectedLabelColor = colors.brandInk,
                                            selectedLeadingIconColor = colors.brandInk,
                                        ),
                                    )
                                }
                            }

                            // Client picker
                            Text(
                                text = stringResource(R.string.sessions_client_label),
                                style = MaterialTheme.typography.labelLarge,
                                color = MaterialTheme.colorScheme.onSurface,
                            )
                            if (activeLauncher.clients.isEmpty()) {
                                Text(
                                    text = stringResource(R.string.sessions_no_clients),
                                    style = MaterialTheme.typography.bodySmall,
                                    color = colors.mutedForeground,
                                )
                            } else {
                                FlowRow(
                                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                                    verticalArrangement = Arrangement.spacedBy(6.dp),
                                ) {
                                    for (clientName in activeLauncher.clients) {
                                        val selected = clientName == selectedClient
                                        val display = resolveClientIconKind(clientName)?.displayName ?: clientName
                                        FilterChip(
                                            selected = selected,
                                            onClick = { selectedClient = clientName },
                                            leadingIcon = {
                                                ClientIcon(kind = clientName)
                                            },
                                            label = { Text(display) },
                                            colors = FilterChipDefaults.filterChipColors(
                                                selectedContainerColor = colors.brandSoft,
                                                selectedLabelColor = colors.brandInk,
                                            ),
                                        )
                                    }
                                }
                            }

                            // Project picker with search
                            Text(
                                text = stringResource(R.string.sessions_project_label),
                                style = MaterialTheme.typography.labelLarge,
                                color = MaterialTheme.colorScheme.onSurface,
                            )
                            if (activeLauncher.projects.isEmpty()) {
                                Text(
                                    text = stringResource(R.string.sessions_no_projects),
                                    style = MaterialTheme.typography.bodySmall,
                                    color = colors.mutedForeground,
                                )
                            } else {
                                OutlinedTextField(
                                    value = projectQuery,
                                    onValueChange = { projectQuery = it },
                                    modifier = Modifier.fillMaxWidth(),
                                    placeholder = { Text(stringResource(R.string.sessions_project_search_placeholder)) },
                                    singleLine = true,
                                    shape = RoundedCornerShape(12.dp),
                                    leadingIcon = {
                                        Icon(
                                            imageVector = Icons.Outlined.Search,
                                            contentDescription = null,
                                            tint = colors.mutedForeground,
                                        )
                                    },
                                    trailingIcon = {
                                        if (projectQuery.isNotEmpty()) {
                                            IconButton(onClick = { projectQuery = "" }) {
                                                Icon(
                                                    imageVector = Icons.Outlined.Close,
                                                    contentDescription = null,
                                                    tint = colors.mutedForeground,
                                                )
                                            }
                                        }
                                    },
                                    colors = OutlinedTextFieldDefaults.colors(
                                        focusedBorderColor = colors.brand,
                                        unfocusedBorderColor = colors.border,
                                    ),
                                )

                                Surface(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .heightIn(max = 220.dp),
                                    shape = RoundedCornerShape(12.dp),
                                    color = colors.canvas,
                                    border = BorderStroke(1.dp, colors.border),
                                ) {
                                    if (filteredProjects.isEmpty()) {
                                        Text(
                                            text = stringResource(R.string.sessions_project_no_match),
                                            style = MaterialTheme.typography.bodySmall,
                                            color = colors.mutedForeground,
                                            modifier = Modifier.padding(14.dp),
                                        )
                                    } else {
                                        LazyColumn {
                                            items(filteredProjects, key = { it }) { project ->
                                                val isSelected = project == selectedProject
                                                Row(
                                                    modifier = Modifier
                                                        .fillMaxWidth()
                                                        .background(
                                                            if (isSelected) colors.brandSoft else colors.canvas,
                                                        )
                                                        .clickable { selectedProject = project }
                                                        .padding(horizontal = 12.dp, vertical = 10.dp),
                                                    verticalAlignment = Alignment.CenterVertically,
                                                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                                                ) {
                                                    Icon(
                                                        imageVector = Icons.Outlined.Folder,
                                                        contentDescription = null,
                                                        tint = if (isSelected) colors.brandInk else colors.mutedForeground,
                                                        modifier = Modifier.size(16.dp),
                                                    )
                                                    Text(
                                                        text = project,
                                                        style = KoineCodeSmallStyle.copy(
                                                            fontWeight = if (isSelected) FontWeight.SemiBold else FontWeight.Normal,
                                                        ),
                                                        color = if (isSelected) colors.brandInk else MaterialTheme.colorScheme.onSurface,
                                                        maxLines = 2,
                                                        overflow = TextOverflow.Ellipsis,
                                                        modifier = Modifier.weight(1f),
                                                    )
                                                }
                                                HorizontalDivider(color = colors.border.copy(alpha = 0.5f))
                                            }
                                        }
                                    }
                                }
                            }

                            // Optional first message
                            OutlinedTextField(
                                value = firstMessage,
                                onValueChange = { firstMessage = it },
                                modifier = Modifier.fillMaxWidth(),
                                label = { Text(stringResource(R.string.sessions_first_message_label)) },
                                placeholder = { Text(stringResource(R.string.sessions_first_message_placeholder)) },
                                supportingText = { Text(stringResource(R.string.sessions_first_message_hint)) },
                                minLines = 2,
                                maxLines = 4,
                                shape = RoundedCornerShape(12.dp),
                                colors = OutlinedTextFieldDefaults.colors(
                                    focusedBorderColor = colors.brand,
                                    unfocusedBorderColor = colors.border,
                                ),
                            )

                            Button(
                                onClick = {
                                    val client = selectedClient ?: return@Button
                                    val project = selectedProject ?: return@Button
                                    val msg = firstMessage.trim().takeIf { it.isNotEmpty() }
                                    onStartSession(activeLauncher.id, client, project, msg)
                                    firstMessage = ""
                                },
                                enabled = canSubmit,
                                modifier = Modifier.fillMaxWidth(),
                                shape = RoundedCornerShape(12.dp),
                                colors = ButtonDefaults.buttonColors(containerColor = colors.brand),
                            ) {
                                if (isSubmitting) {
                                    CircularProgressIndicator(
                                        modifier = Modifier.size(18.dp),
                                        strokeWidth = 2.dp,
                                        color = MaterialTheme.colorScheme.onPrimary,
                                    )
                                    Spacer(Modifier.width(8.dp))
                                } else {
                                    Icon(
                                        imageVector = Icons.Outlined.PlayArrow,
                                        contentDescription = null,
                                        modifier = Modifier.size(18.dp),
                                    )
                                    Spacer(Modifier.width(6.dp))
                                }
                                Text(stringResource(R.string.sessions_open_button))
                            }
                        }
                    }
                }

                // Open sessions for selected machine
                item(key = "sessions_open_header") {
                    Text(
                        text = stringResource(
                            R.string.sessions_open_list_title,
                            LaunchLogic.machineLabel(activeLauncher, hostLabels),
                        ),
                        style = MaterialTheme.typography.titleSmall,
                        color = colors.mutedForeground,
                        modifier = Modifier.padding(top = 4.dp),
                    )
                }

                if (activeLauncher.sessions.isEmpty()) {
                    item(key = "sessions_open_empty") {
                        Surface(
                            modifier = Modifier.fillMaxWidth(),
                            shape = RoundedCornerShape(14.dp),
                            color = colors.card,
                            border = BorderStroke(1.dp, colors.border),
                        ) {
                            Text(
                                text = stringResource(R.string.sessions_open_list_empty),
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.mutedForeground,
                                modifier = Modifier.padding(14.dp),
                            )
                        }
                    }
                } else {
                    items(activeLauncher.sessions, key = { "${activeLauncher.id}:${it.name}" }) { session ->
                        val shows = activeLauncher.terminal
                        OpenSessionCard(
                            session = session,
                            viewOnly = shows == "view",
                            onOpen = if (shows == "view" || shows == "control") {
                                { onOpenTerminal(activeLauncher.id, session.name) }
                            } else {
                                null
                            },
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun SessionOpenStatusCard(
    status: SessionOpenStatus,
    onOpenChat: (ChatTarget.Agent) -> Unit,
    onDismiss: () -> Unit,
) {
    val colors = KoineTheme.colors
    val containerColor = when (status) {
        is SessionOpenStatus.Opening -> colors.brandSoft
        is SessionOpenStatus.Opened -> colors.online.copy(alpha = 0.12f)
        is SessionOpenStatus.LauncherError,
        is SessionOpenStatus.LauncherDisconnected,
        is SessionOpenStatus.TimedOut,
        -> colors.dangerSoft
    }
    val borderColor = when (status) {
        is SessionOpenStatus.Opening -> colors.brand.copy(alpha = 0.35f)
        is SessionOpenStatus.Opened -> colors.online.copy(alpha = 0.4f)
        is SessionOpenStatus.LauncherError,
        is SessionOpenStatus.LauncherDisconnected,
        is SessionOpenStatus.TimedOut,
        -> colors.danger.copy(alpha = 0.35f)
    }

    Surface(
        modifier = Modifier.fillMaxWidth(),
        shape = RoundedCornerShape(14.dp),
        color = containerColor,
        border = BorderStroke(1.dp, borderColor),
    ) {
        Column(
            modifier = Modifier.padding(12.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                when (status) {
                    is SessionOpenStatus.Opening -> {
                        CircularProgressIndicator(
                            modifier = Modifier.size(18.dp),
                            strokeWidth = 2.dp,
                            color = colors.brandInk,
                        )
                    }
                    is SessionOpenStatus.Opened -> {
                        Icon(
                            imageVector = Icons.Outlined.CheckCircle,
                            contentDescription = null,
                            tint = colors.online,
                            modifier = Modifier.size(18.dp),
                        )
                    }
                    is SessionOpenStatus.LauncherError,
                    is SessionOpenStatus.LauncherDisconnected,
                    is SessionOpenStatus.TimedOut,
                    -> {
                        Icon(
                            imageVector = Icons.Outlined.ErrorOutline,
                            contentDescription = null,
                            tint = colors.danger,
                            modifier = Modifier.size(18.dp),
                        )
                    }
                }

                val message = when (status) {
                    is SessionOpenStatus.Opening -> stringResource(R.string.sessions_status_opening)
                    is SessionOpenStatus.Opened -> {
                        if (status.agentDisplayName != null) {
                            stringResource(R.string.sessions_status_opened_agent, status.agentDisplayName)
                        } else {
                            stringResource(R.string.sessions_status_opened_waiting_agent)
                        }
                    }
                    is SessionOpenStatus.LauncherError -> stringResource(R.string.sessions_status_launcher_error, status.reason)
                    is SessionOpenStatus.LauncherDisconnected -> stringResource(R.string.sessions_status_launcher_disconnected)
                    is SessionOpenStatus.TimedOut -> stringResource(R.string.sessions_status_timeout)
                }

                Text(
                    text = message,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurface,
                    modifier = Modifier.weight(1f),
                )

                if (status !is SessionOpenStatus.Opening) {
                    IconButton(onClick = onDismiss, modifier = Modifier.size(28.dp)) {
                        Icon(
                            imageVector = Icons.Outlined.Close,
                            contentDescription = stringResource(R.string.action_close),
                            modifier = Modifier.size(16.dp),
                        )
                    }
                }
            }

            if (status is SessionOpenStatus.Opened && status.agentIdentity != null) {
                OutlinedButton(
                    onClick = { onOpenChat(ChatTarget.Agent(status.agentIdentity)) },
                    shape = RoundedCornerShape(10.dp),
                ) {
                    Icon(
                        imageVector = Icons.Outlined.ChatBubbleOutline,
                        contentDescription = null,
                        modifier = Modifier.size(16.dp),
                    )
                    Spacer(Modifier.width(6.dp))
                    Text(stringResource(R.string.sessions_go_to_chat))
                }
            }
        }
    }
}

@Composable
private fun OpenSessionCard(session: LauncherSession, viewOnly: Boolean, onOpen: (() -> Unit)?) {
    val colors = KoineTheme.colors
    val clientLabel = resolveClientIconKind(session.client)?.displayName ?: session.client
    Surface(
        modifier = Modifier.fillMaxWidth(),
        shape = RoundedCornerShape(14.dp),
        color = colors.card,
        border = BorderStroke(1.dp, colors.border),
    ) {
        Column(
            modifier = Modifier.padding(12.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                if (session.client.isNotBlank()) {
                    ClientIcon(kind = session.client)
                }
                Text(
                    text = clientLabel,
                    style = MaterialTheme.typography.titleSmall,
                    color = MaterialTheme.colorScheme.onSurface,
                    modifier = Modifier.weight(1f),
                )
                Text(
                    text = session.name,
                    style = KoineCodeSmallStyle,
                    color = colors.mutedForeground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            if (session.project.isNotBlank()) {
                Text(
                    text = session.project,
                    style = KoineCodeSmallStyle,
                    color = colors.mutedForeground,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            if (onOpen != null) {
                TextButton(onClick = onOpen, modifier = Modifier.align(Alignment.End).testTag("session_terminal_${session.name}")) {
                    Icon(Icons.Outlined.Terminal, contentDescription = null, modifier = Modifier.size(18.dp))
                    Spacer(Modifier.width(8.dp))
                    Text(stringResource(if (viewOnly) R.string.agent_detail_view_console else R.string.agent_detail_open_console))
                }
            }
        }
    }
}
