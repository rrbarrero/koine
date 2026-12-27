package dev.koine.android.ui.devices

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
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material.icons.outlined.DeleteOutline
import androidx.compose.material.icons.outlined.Fingerprint
import androidx.compose.material.icons.outlined.Info
import androidx.compose.material.icons.outlined.NotificationsActive
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material.icons.outlined.Smartphone
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import dev.koine.android.R
import dev.koine.android.data.model.DeviceRecord
import dev.koine.android.ui.theme.KoineTheme

@Composable
fun DevicesScreen(
    devices: List<DeviceRecord>,
    pushAvailable: Boolean,
    isLoading: Boolean,
    revokingIds: Set<String>,
    onBack: () -> Unit,
    onRefresh: () -> Unit,
    onRevoke: (DeviceRecord) -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = KoineTheme.colors
    var confirmRevokeTarget by remember { mutableStateOf<DeviceRecord?>(null) }

    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.canvas),
    ) {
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
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    IconButton(onClick = onBack) {
                        Icon(
                            imageVector = Icons.AutoMirrored.Outlined.ArrowBack,
                            contentDescription = stringResource(R.string.chats_back_cd),
                            tint = MaterialTheme.colorScheme.onSurface,
                        )
                    }
                    Text(
                        text = stringResource(R.string.devices_title),
                        style = MaterialTheme.typography.titleLarge,
                        color = MaterialTheme.colorScheme.onSurface,
                    )
                }
                IconButton(onClick = onRefresh) {
                    Icon(
                        imageVector = Icons.Outlined.Refresh,
                        contentDescription = stringResource(R.string.chats_refresh_cd),
                        tint = colors.mutedForeground,
                    )
                }
            }
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .height(1.dp)
                    .background(colors.border),
            )
        }

        LazyColumn(
            modifier = Modifier
                .fillMaxSize()
                .navigationBarsPadding(),
            contentPadding = PaddingValues(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            if (!pushAvailable) {
                item(key = "push_unavailable") {
                    Surface(
                        shape = RoundedCornerShape(14.dp),
                        color = colors.amberSoft,
                        border = BorderStroke(1.dp, colors.amberBorder),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Row(
                            modifier = Modifier.padding(12.dp),
                            horizontalArrangement = Arrangement.spacedBy(10.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Icon(
                                imageVector = Icons.Outlined.Info,
                                contentDescription = null,
                                tint = colors.amberInk,
                                modifier = Modifier.size(18.dp),
                            )
                            Text(
                                text = stringResource(R.string.devices_push_unavailable),
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.amberInk,
                            )
                        }
                    }
                }
            }

            if (isLoading && devices.isEmpty()) {
                item(key = "devices_loading") {
                    Box(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(32.dp),
                        contentAlignment = Alignment.Center,
                    ) {
                        CircularProgressIndicator(color = colors.brand)
                    }
                }
            } else if (devices.isEmpty()) {
                item(key = "devices_empty") {
                    Surface(
                        shape = RoundedCornerShape(18.dp),
                        color = colors.card,
                        border = BorderStroke(1.dp, colors.border),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Text(
                            text = stringResource(R.string.devices_empty),
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.mutedForeground,
                            modifier = Modifier.padding(24.dp),
                        )
                    }
                }
            } else {
                items(devices, key = { it.id }) { device ->
                    DeviceCard(
                        device = device,
                        isRevoking = device.id in revokingIds,
                        onRevokeClick = { confirmRevokeTarget = device },
                    )
                }
            }
        }
    }

    val target = confirmRevokeTarget
    if (target != null) {
        AlertDialog(
            onDismissRequest = { confirmRevokeTarget = null },
            containerColor = colors.cardSubtle,
            titleContentColor = MaterialTheme.colorScheme.onSurface,
            textContentColor = MaterialTheme.colorScheme.onSurface,
            title = { Text(stringResource(R.string.devices_revoke_confirm_title)) },
            text = { Text(stringResource(R.string.devices_revoke_confirm_body, target.name)) },
            confirmButton = {
                Button(
                    onClick = {
                        confirmRevokeTarget = null
                        onRevoke(target)
                    },
                    colors = ButtonDefaults.buttonColors(
                        containerColor = MaterialTheme.colorScheme.error,
                        contentColor = MaterialTheme.colorScheme.onError,
                    ),
                ) {
                    Text(stringResource(R.string.devices_revoke))
                }
            },
            dismissButton = {
                TextButton(onClick = { confirmRevokeTarget = null }) {
                    Text(stringResource(R.string.approvals_cancel))
                }
            },
        )
    }
}

@Composable
private fun DeviceCard(
    device: DeviceRecord,
    isRevoking: Boolean,
    onRevokeClick: () -> Unit,
) {
    val colors = KoineTheme.colors
    Surface(
        shape = RoundedCornerShape(16.dp),
        color = colors.card,
        border = BorderStroke(1.dp, if (device.current) colors.brand else colors.border),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(14.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Box(
                modifier = Modifier
                    .size(42.dp)
                    .clip(RoundedCornerShape(12.dp))
                    .background(if (device.current) colors.brandSoft else colors.cardSubtle),
                contentAlignment = Alignment.Center,
            ) {
                Icon(
                    imageVector = Icons.Outlined.Smartphone,
                    contentDescription = null,
                    tint = if (device.current) colors.brandInk else colors.mutedForeground,
                    modifier = Modifier.size(22.dp),
                )
            }

            Column(
                modifier = Modifier.weight(1f),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Text(
                        text = device.name,
                        style = MaterialTheme.typography.titleMedium,
                        color = MaterialTheme.colorScheme.onSurface,
                    )
                    if (device.current) {
                        Surface(
                            shape = RoundedCornerShape(6.dp),
                            color = colors.brandSoft,
                        ) {
                            Text(
                                text = stringResource(R.string.devices_current_badge),
                                style = MaterialTheme.typography.labelSmall,
                                color = colors.brandInk,
                                modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp),
                            )
                        }
                    }
                }

                if (device.push) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(4.dp),
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.NotificationsActive,
                            contentDescription = null,
                            tint = colors.online,
                            modifier = Modifier.size(14.dp),
                        )
                        Text(
                            text = stringResource(R.string.devices_push_active),
                            style = MaterialTheme.typography.labelSmall,
                            color = colors.onlineInk,
                        )
                    }
                }
            }

            OutlinedButton(
                onClick = onRevokeClick,
                enabled = !isRevoking,
                shape = RoundedCornerShape(10.dp),
                border = BorderStroke(1.dp, colors.dangerBorder),
                colors = ButtonDefaults.outlinedButtonColors(contentColor = colors.dangerInk),
                contentPadding = PaddingValues(horizontal = 10.dp, vertical = 6.dp),
            ) {
                if (isRevoking) {
                    CircularProgressIndicator(modifier = Modifier.size(14.dp), strokeWidth = 2.dp)
                } else {
                    Icon(
                        imageVector = Icons.Outlined.DeleteOutline,
                        contentDescription = null,
                        modifier = Modifier.size(16.dp),
                    )
                    Spacer(Modifier.size(4.dp))
                    Text(
                        text = stringResource(R.string.devices_revoke),
                        style = MaterialTheme.typography.labelSmall,
                    )
                }
            }
        }
    }
}

@Composable
fun BiometricEnrollmentOfferDialog(
    defaultDeviceName: String,
    onEnable: (String) -> Unit,
    onSkip: () -> Unit,
) {
    val colors = KoineTheme.colors
    var name by rememberSaveable { mutableStateOf(defaultDeviceName.take(64)) }

    AlertDialog(
        onDismissRequest = onSkip,
        containerColor = colors.cardSubtle,
        titleContentColor = MaterialTheme.colorScheme.onSurface,
        textContentColor = MaterialTheme.colorScheme.onSurface,
        icon = {
            Icon(
                imageVector = Icons.Outlined.Fingerprint,
                contentDescription = null,
                tint = colors.brandInk,
                modifier = Modifier.size(32.dp),
            )
        },
        title = { Text(stringResource(R.string.biometric_offer_title)) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Text(
                    text = stringResource(R.string.biometric_offer_body),
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.mutedForeground,
                )
                OutlinedTextField(
                    value = name,
                    onValueChange = { name = it.take(64) },
                    label = { Text(stringResource(R.string.biometric_offer_device_name)) },
                    singleLine = true,
                    shape = RoundedCornerShape(12.dp),
                    modifier = Modifier.fillMaxWidth(),
                )
            }
        },
        confirmButton = {
            Button(
                onClick = { onEnable(name.trim().ifBlank { defaultDeviceName }) },
                enabled = name.trim().isNotEmpty(),
                colors = ButtonDefaults.buttonColors(containerColor = colors.brand),
            ) {
                Text(stringResource(R.string.biometric_offer_enable))
            }
        },
        dismissButton = {
            TextButton(onClick = onSkip) {
                Text(stringResource(R.string.biometric_offer_skip))
            }
        },
    )
}
