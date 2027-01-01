package dev.koine.android.ui.components

import androidx.compose.runtime.staticCompositionLocalOf
import dev.koine.android.data.model.WaitingAlert

/** What can be done about an agent that may be stuck, the same wherever its alert shows. */
class WaitingActions(
    val onHide: ((WaitingAlert) -> Unit)? = null,
    /** Only for a session where koine stopped; asked for confirmation before. */
    val onCloseSession: ((WaitingAlert) -> Unit)? = null,
    /** Opens its terminal in the panel, or null if its launcher does not show it. */
    val terminalOf: (WaitingAlert) -> (() -> Unit)? = { null },
    val busyIds: Set<String> = emptySet(),
)

val LocalWaitingActions = staticCompositionLocalOf { WaitingActions() }
