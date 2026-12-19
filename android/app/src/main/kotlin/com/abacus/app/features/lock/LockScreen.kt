package com.abacus.app.features.lock

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.FilterChip
import androidx.compose.material3.FilterChipDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import com.abacus.app.R
import com.abacus.app.components.AbacusCard
import com.abacus.app.components.abacusTextFieldColors
import com.abacus.app.theme.LocalAbacusTheme
import com.abacus.core.application.BiometricUnlockResult
import com.abacus.core.application.UnlockFlow
import kotlinx.coroutines.launch

@Composable
fun LockScreen(
    unlockFlow: UnlockFlow,
    biometricAvailable: Boolean,
    isForeground: Boolean,
    errorMessage: String?,
    onBiometricUnlock: suspend () -> BiometricUnlockResult,
    onPasswordUnlock: suspend (String) -> Unit,
    onRecoveryUnlock: suspend (String) -> Unit,
    onUsePassword: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val theme = LocalAbacusTheme.current
    val scope = rememberCoroutineScope()
    val flowState by unlockFlow.state.collectAsState()

    var useRecovery by remember { mutableStateOf(false) }
    var credential by remember { mutableStateOf("") }
    var isWorking by remember { mutableStateOf(false) }
    val focusRequester = remember { FocusRequester() }

    LaunchedEffect(flowState.requestId, isForeground, biometricAvailable) {
        if (isForeground) {
            unlockFlow.startAutomatically(
                available = biometricAvailable,
                isPresented = true,
                authenticate = onBiometricUnlock,
            )
        }
    }

    LaunchedEffect(flowState.showsPassword) {
        if (flowState.showsPassword) {
            useRecovery = false
            runCatching { focusRequester.requestFocus() }
        } else {
            credential = ""
        }
    }

    DisposableEffect(Unit) {
        onDispose {
            credential = ""
        }
    }

    fun submit() {
        if (credential.isEmpty() || isWorking) return
        val value = credential
        val recovery = useRecovery
        credential = ""
        isWorking = true
        scope.launch {
            try {
                if (recovery) {
                    onRecoveryUnlock(value)
                } else {
                    onPasswordUnlock(value)
                }
            } catch (_: Throwable) {
                // errorMessage is propagated by AppComposition.authError
            } finally {
                isWorking = false
            }
        }
    }

    Box(
        modifier = modifier
            .fillMaxSize()
            .background(theme.background)
            .testTag("unlock.root"),
        contentAlignment = Alignment.Center,
    ) {
        Column(
            modifier = Modifier
                .widthIn(max = 420.dp)
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .padding(theme.spacing.lg),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(theme.spacing.md),
        ) {
            Icon(
                painter = painterResource(id = R.drawable.ic_lock),
                contentDescription = null,
                tint = theme.accent,
                modifier = Modifier.size(44.dp),
            )
            Text(
                text = "Abacus",
                style = theme.typography.pageTitle,
                color = theme.primaryText,
            )
            Text(
                text = "Abacus 已锁定",
                style = theme.typography.sectionTitle,
                color = theme.secondaryText,
            )

            AbacusCard {
                if (flowState.isAuthenticating || !flowState.showsPassword) {
                    Column(
                        horizontalAlignment = Alignment.CenterHorizontally,
                        verticalArrangement = Arrangement.spacedBy(theme.spacing.md),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        CircularProgressIndicator(color = theme.accent)
                        Text(
                            text = "请使用指纹或面容解锁",
                            style = theme.typography.body,
                            color = theme.secondaryText,
                            modifier = Modifier.testTag("unlock.authenticating"),
                        )
                        TextButton(
                            onClick = onUsePassword,
                            modifier = Modifier.testTag("unlock.usePassword"),
                        ) {
                            Text("使用密码或恢复密钥", color = theme.accent)
                        }
                    }
                } else {
                    if (biometricAvailable) {
                        OutlinedButton(
                            onClick = {
                                if (isWorking) return@OutlinedButton
                                isWorking = true
                                scope.launch {
                                    try {
                                        unlockFlow.requestBiometrics(
                                            available = biometricAvailable,
                                            authenticate = onBiometricUnlock,
                                        )
                                    } finally {
                                        isWorking = false
                                    }
                                }
                            },
                            enabled = !isWorking,
                            modifier = Modifier
                                .fillMaxWidth()
                                .testTag("unlock.biometric"),
                        ) {
                            Text("使用生物识别解锁", color = theme.accent)
                        }
                    }

                    Row(
                        horizontalArrangement = Arrangement.spacedBy(theme.spacing.sm),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        FilterChip(
                            selected = !useRecovery,
                            onClick = {
                                if (!isWorking && useRecovery) {
                                    useRecovery = false
                                    credential = ""
                                }
                            },
                            label = { Text("密码") },
                            colors = FilterChipDefaults.filterChipColors(
                                selectedContainerColor = theme.accent.copy(alpha = 0.16f),
                                selectedLabelColor = theme.accent,
                            ),
                            modifier = Modifier
                                .weight(1f)
                                .testTag("unlock.mode.password"),
                        )
                        FilterChip(
                            selected = useRecovery,
                            onClick = {
                                if (!isWorking && !useRecovery) {
                                    useRecovery = true
                                    credential = ""
                                }
                            },
                            label = { Text("恢复密钥") },
                            colors = FilterChipDefaults.filterChipColors(
                                selectedContainerColor = theme.accent.copy(alpha = 0.16f),
                                selectedLabelColor = theme.accent,
                            ),
                            modifier = Modifier
                                .weight(1f)
                                .testTag("unlock.mode.recovery"),
                        )
                    }

                    OutlinedTextField(
                        value = credential,
                        onValueChange = { credential = it },
                        label = { Text(if (useRecovery) "恢复密钥" else "应用密码") },
                        visualTransformation = PasswordVisualTransformation(),
                        singleLine = true,
                        enabled = !isWorking,
                        colors = abacusTextFieldColors(),
                        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done),
                        keyboardActions = KeyboardActions(onDone = { submit() }),
                        modifier = Modifier
                            .fillMaxWidth()
                            .focusRequester(focusRequester)
                            .testTag(if (useRecovery) "unlock.recovery" else "unlock.password"),
                    )

                    if (errorMessage != null) {
                        Text(
                            text = errorMessage,
                            style = theme.typography.caption,
                            color = theme.expense,
                            modifier = Modifier.testTag("unlock.error"),
                        )
                    }

                    Button(
                        onClick = { submit() },
                        enabled = credential.isNotEmpty() && !isWorking,
                        colors = ButtonDefaults.buttonColors(
                            containerColor = theme.accent,
                            contentColor = theme.onAccent,
                        ),
                        modifier = Modifier
                            .fillMaxWidth()
                            .testTag("unlock.submit"),
                    ) {
                        if (isWorking) {
                            CircularProgressIndicator(
                                color = theme.onAccent,
                                strokeWidth = 2.dp,
                                modifier = Modifier.size(18.dp),
                            )
                        } else {
                            Text("解锁")
                        }
                    }
                }
            }
        }
    }
}
