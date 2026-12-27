package dev.koine.android

import android.graphics.Color
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.viewModels
import androidx.compose.foundation.background
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.koine.android.ui.AppScreen
import dev.koine.android.ui.AppViewModel
import dev.koine.android.ui.MainShell
import dev.koine.android.ui.components.KoineBrandMark
import dev.koine.android.ui.login.LoginScreen
import dev.koine.android.ui.theme.KoineTheme

class MainActivity : ComponentActivity() {

    private val viewModel: AppViewModel by viewModels()

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()

        setContent {
            val darkTheme = isSystemInDarkTheme()
            LaunchedEffect(darkTheme) {
                enableEdgeToEdge(
                    statusBarStyle = SystemBarStyle.auto(
                        Color.TRANSPARENT,
                        Color.TRANSPARENT,
                    ) { darkTheme },
                    navigationBarStyle = SystemBarStyle.auto(
                        Color.TRANSPARENT,
                        Color.TRANSPARENT,
                    ) { darkTheme },
                )
            }

            val lifecycleOwner = LocalLifecycleOwner.current
            DisposableEffect(lifecycleOwner) {
                val observer = LifecycleEventObserver { _, event ->
                    when (event) {
                        Lifecycle.Event.ON_START -> viewModel.onForegroundStart()
                        Lifecycle.Event.ON_STOP -> viewModel.onForegroundStop()
                        else -> Unit
                    }
                }
                lifecycleOwner.lifecycle.addObserver(observer)
                onDispose { lifecycleOwner.lifecycle.removeObserver(observer) }
            }

            val state by viewModel.uiState.collectAsStateWithLifecycle()

            KoineTheme(darkTheme = darkTheme) {
                when (state.screen) {
                    AppScreen.Splash -> {
                        Box(
                            modifier = Modifier
                                .fillMaxSize()
                                .background(KoineTheme.colors.canvas),
                            contentAlignment = Alignment.Center,
                        ) {
                            KoineBrandMark(size = 64.dp)
                        }
                    }

                    AppScreen.Login -> {
                        LoginScreen(
                            state = state.loginState,
                            onServerUrlChange = viewModel::onServerUrlChange,
                            onUsernameChange = viewModel::onUsernameChange,
                            onPasswordChange = viewModel::onPasswordChange,
                            onTotpCodeChange = viewModel::onTotpCodeChange,
                            onSubmitCredentials = viewModel::submitCredentials,
                            onSubmitTotp = viewModel::submitTotp,
                            onBackToCredentials = viewModel::onBackToCredentials,
                        )
                    }

                    AppScreen.Main -> {
                        MainShell(
                            username = state.session?.username.orEmpty(),
                            connectionIndicator = state.connectionIndicator,
                            selectedTab = state.selectedTab,
                            approvals = state.approvals,
                            cards = state.cards,
                            hostLabels = state.hostLabels,
                            isLoadingApprovals = state.isLoadingApprovals,
                            decidingIds = state.decidingIds,
                            errorMessage = state.errorMessage,
                            onSelectTab = viewModel::selectTab,
                            onRefreshApprovals = viewModel::refreshApprovals,
                            onApprove = viewModel::approve,
                            onDeny = viewModel::deny,
                            onDismissError = viewModel::dismissError,
                            onLogout = viewModel::logout,
                        )
                    }
                }
            }
        }
    }
}
