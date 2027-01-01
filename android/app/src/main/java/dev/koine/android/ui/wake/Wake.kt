package dev.koine.android.ui.wake

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import dev.koine.android.R
import dev.koine.android.data.launch.Sleeping
import dev.koine.android.ui.theme.KoineTheme

/** Who is asleep, the same wherever an agent shows, and how to wake it. */
class WakeActions(
    val sleeping: (agent: String) -> Sleeping? = { null },
    val waking: Set<String> = emptySet(),
    val onWake: (agent: String, name: String) -> Unit = { _, _ -> },
)

val LocalWakeActions = staticCompositionLocalOf { WakeActions() }

/** Those of [agents] that are asleep. */
@Composable
fun asleepAmong(agents: Collection<String>): Set<String> {
    val actions = LocalWakeActions.current
    return agents.filterTo(mutableSetOf()) { actions.sleeping(it) != null }
}

@Composable
fun presenceWord(agent: String, online: Boolean): String = stringResource(
    when {
        online -> R.string.agents_status_online
        LocalWakeActions.current.sleeping(agent) != null -> R.string.agents_status_asleep
        else -> R.string.agents_status_offline
    },
)

/** Why it is asleep, and the button that wakes it if its launcher can. */
@Composable
fun AsleepBar(agent: String, name: String, modifier: Modifier = Modifier, note: String? = null) {
    val actions = LocalWakeActions.current
    val at = actions.sleeping(agent) ?: return
    val colors = KoineTheme.colors
    val waking = agent in actions.waking
    Row(
        modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(12.dp))
            .background(colors.cardSubtle)
            .padding(horizontal = 12.dp, vertical = 8.dp)
            .testTag("asleep_bar"),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Text(
            listOfNotNull(stringResource(if (at.canWake) R.string.wake_why else R.string.wake_by_hand), note).joinToString(" "),
            style = MaterialTheme.typography.bodySmall,
            color = colors.mutedForeground,
            modifier = Modifier.weight(1f),
        )
        if (at.canWake) {
            Button(
                onClick = { actions.onWake(agent, name) },
                enabled = !waking,
                colors = ButtonDefaults.buttonColors(containerColor = colors.brand),
                modifier = Modifier.testTag("wake_button"),
            ) { Text(stringResource(if (waking) R.string.wake_waking else R.string.wake_button), maxLines = 1) }
        }
    }
}
