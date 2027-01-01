package dev.koine.android.ui

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.requiredWidth
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.test.assertCountEquals
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsEnabled
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.assertTextEquals
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performTextReplacement
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.dp
import dev.koine.android.data.launch.Sleeping
import dev.koine.android.data.model.LauncherInfo
import dev.koine.android.data.model.LauncherSession
import dev.koine.android.data.pictures.Pictures
import dev.koine.android.ui.pictures.PictureDialog
import dev.koine.android.ui.pictures.PicturesState
import dev.koine.android.ui.theme.KoineTheme
import dev.koine.android.ui.wake.AsleepBar
import dev.koine.android.ui.wake.LocalWakeActions
import dev.koine.android.ui.wake.WakeActions
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test

/** Waking an OpenCode agent and choosing an agent's picture (0.13.0). Invented data. */
class Android0130WakeAndPicturesTest {

    @get:Rule
    val composeRule = createComposeRule()

    private var waking by mutableStateOf(emptySet<String>())
    private val asked = mutableListOf<String>()

    private fun bar(features: List<String>) {
        val at = Sleeping(LauncherInfo("team:l-box", "box", features = features), LauncherSession("koine-1"))
        composeRule.setContent {
            KoineTheme {
                CompositionLocalProvider(
                    LocalDensity provides Density(LocalDensity.current.density, 2f),
                    LocalWakeActions provides WakeActions(
                        sleeping = { at.takeIf { _ -> it == "team:ann" } }, waking = waking, onWake = { a, _ -> asked += a },
                    ),
                ) {
                    Box(Modifier.requiredWidth(320.dp)) {
                        AsleepBar("team:ann", "ann")
                        AsleepBar("team:bob", "bob")
                    }
                }
            }
        }
    }

    @Test
    fun oneAsleepIsWokenOnce() {
        bar(listOf("wake"))
        composeRule.onAllNodesWithTag("asleep_bar").assertCountEquals(1)
        composeRule.onNodeWithTag("wake_button").assertIsDisplayed().assertTextEquals("Wake").performClick()
        assertEquals(listOf("team:ann"), asked)
        waking = setOf("team:ann")
        composeRule.onNodeWithTag("wake_button").assertIsNotEnabled().assertTextEquals("Waking…")
        waking = emptySet()
        composeRule.onNodeWithTag("wake_button").assertIsEnabled()
    }

    @Test
    fun anOlderLauncherSaysHowToDoItByHand() {
        bar(emptyList())
        composeRule.onAllNodesWithTag("wake_button").assertCountEquals(0)
        composeRule.onNodeWithText("write something in its terminal", substring = true).assertIsDisplayed()
    }

    @Test
    fun aPictureIsPickedWrittenOrGivenBack() {
        val saved = mutableListOf<String?>()
        var state by mutableStateOf(PicturesState(supported = true, choosing = "team:ann"))
        composeRule.setContent { KoineTheme { PictureDialog(state, "ann", { saved += it }, {}) } }
        composeRule.onNodeWithTag("picture_save").assertIsNotEnabled()
        composeRule.onAllNodesWithTag("picture_own").assertCountEquals(0)
        composeRule.onNodeWithTag("picture_🐼").performScrollTo().performClick()
        composeRule.onNodeWithTag("picture_any").performScrollTo().performTextReplacement("🐳")
        composeRule.onNodeWithTag("picture_save").performClick()
        state = state.copy(pictures = Pictures(chosen = mapOf("team:ann" to "🐳")), error = "a picture is one emoji")
        composeRule.onNodeWithText("a picture is one emoji").assertExists()
        composeRule.onNodeWithTag("picture_own").performScrollTo().performClick()
        assertEquals(listOf("🐼", "🐳", null), saved)
    }
}
