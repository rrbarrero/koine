package dev.koine.android.ui.login

import androidx.compose.animation.AnimatedContent
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.ErrorOutline
import androidx.compose.material.icons.outlined.Fingerprint
import androidx.compose.material.icons.outlined.Info
import androidx.compose.material.icons.outlined.Lock
import androidx.compose.material.icons.outlined.Visibility
import androidx.compose.material.icons.outlined.VisibilityOff
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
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
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusDirection
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.koine.android.R
import dev.koine.android.ui.components.KoineBrandMark
import dev.koine.android.ui.theme.KoineTheme
import dev.koine.android.ui.theme.MartianMonoFontFamily

enum class LoginUiStep {
    Credentials,
    Totp,
    EnrollInWeb,
}

data class LoginUiState(
    val step: LoginUiStep = LoginUiStep.Credentials,
    val serverUrl: String = "",
    val username: String = "",
    val password: String = "",
    val totpCode: String = "",
    val ticket: String = "",
    val isLoading: Boolean = false,
    val errorMessage: String? = null,
    val sessionExpiredNotice: Boolean = false,
    val infoNotice: String? = null,
    val canBiometricSignIn: Boolean = false,
)

@Composable
fun LoginScreen(
    state: LoginUiState,
    onServerUrlChange: (String) -> Unit,
    onUsernameChange: (String) -> Unit,
    onPasswordChange: (String) -> Unit,
    onTotpCodeChange: (String) -> Unit,
    onSubmitCredentials: () -> Unit,
    onSubmitTotp: () -> Unit,
    onBackToCredentials: () -> Unit,
    onBiometricSignIn: () -> Unit = {},
    modifier: Modifier = Modifier,
) {
    val colors = KoineTheme.colors
    val scrollState = rememberScrollState()

    Box(
        modifier = modifier
            .fillMaxSize()
            .background(colors.canvas)
            .statusBarsPadding()
            .navigationBarsPadding()
            .imePadding(),
        contentAlignment = Alignment.Center,
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .widthIn(max = 440.dp)
                .verticalScroll(scrollState)
                .padding(horizontal = 20.dp, vertical = 28.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            KoineBrandMark(size = 56.dp)
            Spacer(Modifier.height(16.dp))
            Text(
                text = stringResource(R.string.app_name),
                style = MaterialTheme.typography.displaySmall,
                color = MaterialTheme.colorScheme.onBackground,
            )
            Spacer(Modifier.height(4.dp))
            Text(
                text = stringResource(R.string.login_subtitle),
                style = MaterialTheme.typography.bodyMedium,
                color = colors.mutedForeground,
                textAlign = TextAlign.Center,
            )

            Spacer(Modifier.height(24.dp))

            if (state.infoNotice != null && state.step == LoginUiStep.Credentials) {
                NoticeBanner(
                    text = state.infoNotice,
                    isError = false,
                )
                Spacer(Modifier.height(14.dp))
            } else if (state.sessionExpiredNotice && state.step == LoginUiStep.Credentials) {
                NoticeBanner(
                    text = stringResource(R.string.status_session_expired),
                    isError = false,
                )
                Spacer(Modifier.height(14.dp))
            }

            if (state.canBiometricSignIn && state.step == LoginUiStep.Credentials) {
                OutlinedButton(
                    onClick = onBiometricSignIn,
                    enabled = !state.isLoading,
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(52.dp),
                    shape = RoundedCornerShape(16.dp),
                    border = androidx.compose.foundation.BorderStroke(1.dp, colors.brand),
                    colors = ButtonDefaults.outlinedButtonColors(
                        containerColor = colors.card,
                        contentColor = colors.brandInk,
                    ),
                ) {
                    Icon(
                        imageVector = Icons.Outlined.Fingerprint,
                        contentDescription = null,
                        modifier = Modifier.size(22.dp),
                    )
                    Spacer(Modifier.size(10.dp))
                    Text(
                        text = stringResource(R.string.biometric_login_btn),
                        style = MaterialTheme.typography.labelLarge,
                    )
                }
                Spacer(Modifier.height(14.dp))
            }

            Surface(
                modifier = Modifier
                    .fillMaxWidth()
                    .border(1.dp, colors.border, RoundedCornerShape(20.dp)),
                shape = RoundedCornerShape(20.dp),
                color = colors.card,
                shadowElevation = 2.dp,
            ) {
                AnimatedContent(
                    targetState = state.step,
                    label = "login_step",
                ) { step ->
                    when (step) {
                        LoginUiStep.Credentials -> CredentialsForm(
                            state = state,
                            onServerUrlChange = onServerUrlChange,
                            onUsernameChange = onUsernameChange,
                            onPasswordChange = onPasswordChange,
                            onSubmit = onSubmitCredentials,
                        )
                        LoginUiStep.Totp -> TotpForm(
                            state = state,
                            onTotpCodeChange = onTotpCodeChange,
                            onSubmit = onSubmitTotp,
                            onBack = onBackToCredentials,
                        )
                        LoginUiStep.EnrollInWeb -> EnrollGuidance(
                            onBack = onBackToCredentials,
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun CredentialsForm(
    state: LoginUiState,
    onServerUrlChange: (String) -> Unit,
    onUsernameChange: (String) -> Unit,
    onPasswordChange: (String) -> Unit,
    onSubmit: () -> Unit,
) {
    val colors = KoineTheme.colors
    val focusManager = LocalFocusManager.current
    var passwordVisible by rememberSaveable { mutableStateOf(false) }

    val fieldColors = OutlinedTextFieldDefaults.colors(
        focusedBorderColor = colors.brand,
        unfocusedBorderColor = colors.inputBorder,
        focusedContainerColor = colors.card,
        unfocusedContainerColor = colors.card,
    )

    Column(
        modifier = Modifier
            .fillMaxWidth()
            .padding(22.dp),
        verticalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        if (state.errorMessage != null) {
            NoticeBanner(text = state.errorMessage, isError = true)
        }

        OutlinedTextField(
            value = state.serverUrl,
            onValueChange = onServerUrlChange,
            modifier = Modifier.fillMaxWidth(),
            label = { Text(stringResource(R.string.login_server_url_label)) },
            placeholder = { Text(stringResource(R.string.login_server_url_placeholder)) },
            supportingText = {
                Text(
                    text = stringResource(R.string.login_server_url_hint_https),
                    color = colors.mutedForeground,
                )
            },
            singleLine = true,
            enabled = !state.isLoading,
            shape = RoundedCornerShape(14.dp),
            colors = fieldColors,
            keyboardOptions = KeyboardOptions(
                keyboardType = KeyboardType.Uri,
                imeAction = ImeAction.Next,
                autoCorrectEnabled = false,
            ),
            keyboardActions = KeyboardActions(
                onNext = { focusManager.moveFocus(FocusDirection.Down) },
            ),
        )

        OutlinedTextField(
            value = state.username,
            onValueChange = onUsernameChange,
            modifier = Modifier.fillMaxWidth(),
            label = { Text(stringResource(R.string.login_username_label)) },
            singleLine = true,
            enabled = !state.isLoading,
            shape = RoundedCornerShape(14.dp),
            colors = fieldColors,
            keyboardOptions = KeyboardOptions(
                keyboardType = KeyboardType.Text,
                capitalization = KeyboardCapitalization.None,
                imeAction = ImeAction.Next,
                autoCorrectEnabled = false,
            ),
            keyboardActions = KeyboardActions(
                onNext = { focusManager.moveFocus(FocusDirection.Down) },
            ),
        )

        OutlinedTextField(
            value = state.password,
            onValueChange = onPasswordChange,
            modifier = Modifier.fillMaxWidth(),
            label = { Text(stringResource(R.string.login_password_label)) },
            singleLine = true,
            enabled = !state.isLoading,
            shape = RoundedCornerShape(14.dp),
            colors = fieldColors,
            visualTransformation = if (passwordVisible) {
                VisualTransformation.None
            } else {
                PasswordVisualTransformation()
            },
            trailingIcon = {
                IconButton(onClick = { passwordVisible = !passwordVisible }) {
                    Icon(
                        imageVector = if (passwordVisible) Icons.Outlined.VisibilityOff else Icons.Outlined.Visibility,
                        contentDescription = stringResource(
                            if (passwordVisible) R.string.login_hide_password else R.string.login_show_password,
                        ),
                    )
                }
            },
            keyboardOptions = KeyboardOptions(
                keyboardType = KeyboardType.Password,
                imeAction = ImeAction.Done,
                autoCorrectEnabled = false,
            ),
            keyboardActions = KeyboardActions(
                onDone = {
                    focusManager.clearFocus()
                    onSubmit()
                },
            ),
        )

        Spacer(Modifier.height(4.dp))

        Button(
            onClick = {
                focusManager.clearFocus()
                onSubmit()
            },
            enabled = !state.isLoading &&
                state.serverUrl.isNotBlank() &&
                state.username.isNotBlank() &&
                state.password.isNotEmpty(),
            modifier = Modifier
                .fillMaxWidth()
                .height(52.dp),
            shape = RoundedCornerShape(14.dp),
            colors = ButtonDefaults.buttonColors(
                containerColor = colors.brand,
                contentColor = MaterialTheme.colorScheme.onPrimary,
            ),
        ) {
            if (state.isLoading) {
                CircularProgressIndicator(
                    modifier = Modifier.size(18.dp),
                    strokeWidth = 2.dp,
                    color = MaterialTheme.colorScheme.onPrimary,
                )
                Spacer(Modifier.size(10.dp))
                Text(stringResource(R.string.login_signing_in))
            } else {
                Text(
                    text = stringResource(R.string.login_continue),
                    style = MaterialTheme.typography.labelLarge,
                )
            }
        }
    }
}

@Composable
private fun TotpForm(
    state: LoginUiState,
    onTotpCodeChange: (String) -> Unit,
    onSubmit: () -> Unit,
    onBack: () -> Unit,
) {
    val colors = KoineTheme.colors
    val focusManager = LocalFocusManager.current

    Column(
        modifier = Modifier
            .fillMaxWidth()
            .padding(22.dp),
        verticalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Box(
                modifier = Modifier
                    .size(36.dp)
                    .clip(RoundedCornerShape(10.dp))
                    .background(colors.brandSoft),
                contentAlignment = Alignment.Center,
            ) {
                Icon(
                    imageVector = Icons.Outlined.Lock,
                    contentDescription = null,
                    tint = colors.brandInk,
                    modifier = Modifier.size(20.dp),
                )
            }
            Text(
                text = stringResource(R.string.totp_title),
                style = MaterialTheme.typography.titleLarge,
            )
        }

        Text(
            text = stringResource(R.string.totp_subtitle),
            style = MaterialTheme.typography.bodyMedium,
            color = colors.mutedForeground,
        )

        if (state.errorMessage != null) {
            NoticeBanner(text = state.errorMessage, isError = true)
        }

        OutlinedTextField(
            value = state.totpCode,
            onValueChange = onTotpCodeChange,
            modifier = Modifier.fillMaxWidth(),
            label = { Text(stringResource(R.string.totp_code_label)) },
            placeholder = { Text(stringResource(R.string.totp_code_placeholder)) },
            singleLine = true,
            enabled = !state.isLoading,
            shape = RoundedCornerShape(14.dp),
            textStyle = MaterialTheme.typography.titleMedium.copy(
                fontFamily = MartianMonoFontFamily,
                letterSpacing = 2.sp,
                fontWeight = FontWeight.Medium,
            ),
            colors = OutlinedTextFieldDefaults.colors(
                focusedBorderColor = colors.brand,
                unfocusedBorderColor = colors.inputBorder,
                focusedContainerColor = colors.card,
                unfocusedContainerColor = colors.card,
            ),
            keyboardOptions = KeyboardOptions(
                keyboardType = KeyboardType.Ascii,
                capitalization = KeyboardCapitalization.None,
                imeAction = ImeAction.Done,
                autoCorrectEnabled = false,
            ),
            keyboardActions = KeyboardActions(
                onDone = {
                    focusManager.clearFocus()
                    onSubmit()
                },
            ),
        )

        Button(
            onClick = {
                focusManager.clearFocus()
                onSubmit()
            },
            enabled = !state.isLoading && state.totpCode.trim().length >= 6,
            modifier = Modifier
                .fillMaxWidth()
                .height(52.dp),
            shape = RoundedCornerShape(14.dp),
            colors = ButtonDefaults.buttonColors(
                containerColor = colors.brand,
                contentColor = MaterialTheme.colorScheme.onPrimary,
            ),
        ) {
            if (state.isLoading) {
                CircularProgressIndicator(
                    modifier = Modifier.size(18.dp),
                    strokeWidth = 2.dp,
                    color = MaterialTheme.colorScheme.onPrimary,
                )
                Spacer(Modifier.size(10.dp))
                Text(stringResource(R.string.totp_verifying))
            } else {
                Text(
                    text = stringResource(R.string.totp_verify),
                    style = MaterialTheme.typography.labelLarge,
                )
            }
        }

        TextButton(
            onClick = onBack,
            enabled = !state.isLoading,
            modifier = Modifier.align(Alignment.CenterHorizontally),
        ) {
            Text(stringResource(R.string.totp_back_to_password))
        }
    }
}

@Composable
private fun EnrollGuidance(
    onBack: () -> Unit,
) {
    val colors = KoineTheme.colors
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .padding(22.dp),
        verticalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Box(
                modifier = Modifier
                    .size(36.dp)
                    .clip(RoundedCornerShape(10.dp))
                    .background(colors.amberSoft),
                contentAlignment = Alignment.Center,
            ) {
                Icon(
                    imageVector = Icons.Outlined.Info,
                    contentDescription = null,
                    tint = colors.amberInk,
                    modifier = Modifier.size(20.dp),
                )
            }
            Text(
                text = stringResource(R.string.enroll_title),
                style = MaterialTheme.typography.titleMedium,
            )
        }

        Text(
            text = stringResource(R.string.enroll_body),
            style = MaterialTheme.typography.bodyMedium,
            color = colors.mutedForeground,
        )

        Button(
            onClick = onBack,
            modifier = Modifier
                .fillMaxWidth()
                .height(48.dp),
            shape = RoundedCornerShape(14.dp),
            colors = ButtonDefaults.buttonColors(
                containerColor = colors.brand,
                contentColor = MaterialTheme.colorScheme.onPrimary,
            ),
        ) {
            Text(stringResource(R.string.enroll_back))
        }
    }
}

@Composable
private fun NoticeBanner(
    text: String,
    isError: Boolean,
) {
    val colors = KoineTheme.colors
    val bg = if (isError) colors.dangerSoft else colors.amberSoft
    val border = if (isError) colors.dangerBorder else colors.amberBorder
    val ink = if (isError) colors.dangerInk else colors.amberInk

    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(12.dp))
            .background(bg)
            .border(1.dp, border, RoundedCornerShape(12.dp))
            .padding(horizontal = 12.dp, vertical = 10.dp),
        verticalAlignment = Alignment.Top,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Icon(
            imageVector = if (isError) Icons.Outlined.ErrorOutline else Icons.Outlined.Info,
            contentDescription = null,
            tint = ink,
            modifier = Modifier
                .padding(top = 1.dp)
                .size(18.dp),
        )
        Text(
            text = text,
            style = MaterialTheme.typography.bodySmall,
            color = ink,
        )
    }
}
