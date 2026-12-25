use serde::{Deserialize, Serialize};

pub const MAX_BIOMETRIC_FAILURES: u32 = 3;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnlockMethod {
    #[default]
    Password,
    RecoveryKey,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BiometricAvailability {
    Available,
    Unavailable,
    Disabled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BiometricOutcome {
    Verified,
    Failed,
    Cancelled,
    Unavailable,
    LockedOut,
    KeyInvalidated,
}

/// Unified unlock state machine implementing `IMP-002` and `IMP-005`:
/// - Auto-prompts Windows Hello when enabled & available on entering the lock screen.
/// - Tracks consecutive failures up to `MAX_BIOMETRIC_FAILURES` (3), then falls back to
///   password input and requests focus on the password field.
/// - Immediately discards stale/late outcomes via monotonic `active_attempt_token`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnlockFlowState {
    pub biometric_available: bool,
    pub biometric_enabled: bool,
    pub biometric_attempt_in_flight: bool,
    pub active_attempt_token: u64,
    pub consecutive_biometric_failures: u32,
    pub biometric_fallback_active: bool,
    pub active_method: UnlockMethod,
    pub focus_password_input: bool,
    pub should_auto_prompt_biometric: bool,
    pub last_notice: Option<String>,
}

impl Default for UnlockFlowState {
    fn default() -> Self {
        Self::new(false, false)
    }
}

impl UnlockFlowState {
    pub fn new(biometric_enabled: bool, biometric_available: bool) -> Self {
        let can_auto = biometric_enabled && biometric_available;
        Self {
            biometric_available,
            biometric_enabled,
            biometric_attempt_in_flight: false,
            active_attempt_token: 0,
            consecutive_biometric_failures: 0,
            biometric_fallback_active: false,
            active_method: UnlockMethod::Password,
            focus_password_input: !can_auto,
            should_auto_prompt_biometric: can_auto,
            last_notice: None,
        }
    }

    pub fn begin_biometric_attempt(&mut self) -> Option<u64> {
        if !self.biometric_enabled
            || !self.biometric_available
            || self.biometric_fallback_active
            || self.biometric_attempt_in_flight
        {
            return None;
        }
        self.active_attempt_token = self.active_attempt_token.wrapping_add(1).max(1);
        self.biometric_attempt_in_flight = true;
        self.should_auto_prompt_biometric = false;
        self.focus_password_input = false;
        Some(self.active_attempt_token)
    }

    /// Processes the outcome for `token`. Returns `false` if the callback is stale and ignored.
    pub fn handle_biometric_outcome(&mut self, token: u64, outcome: BiometricOutcome) -> bool {
        if !self.biometric_attempt_in_flight || token != self.active_attempt_token {
            return false;
        }
        self.biometric_attempt_in_flight = false;
        match outcome {
            BiometricOutcome::Verified => {
                self.consecutive_biometric_failures = 0;
                self.biometric_fallback_active = false;
                self.focus_password_input = false;
                self.last_notice = None;
            }
            BiometricOutcome::Failed => {
                self.consecutive_biometric_failures =
                    self.consecutive_biometric_failures.saturating_add(1);
                if self.consecutive_biometric_failures >= MAX_BIOMETRIC_FAILURES {
                    self.biometric_fallback_active = true;
                    self.active_method = UnlockMethod::Password;
                    self.focus_password_input = true;
                    self.last_notice =
                        Some("Windows Hello 连续验证失败已达 3 次，请改用主密码解锁。".to_owned());
                } else {
                    let remain = MAX_BIOMETRIC_FAILURES - self.consecutive_biometric_failures;
                    self.last_notice = Some(format!(
                        "Windows Hello 验证未通过，还可重试 {remain} 次，或直接输入主密码。"
                    ));
                    self.focus_password_input = false;
                }
            }
            BiometricOutcome::Cancelled => {
                self.biometric_fallback_active = true;
                self.active_method = UnlockMethod::Password;
                self.focus_password_input = true;
                self.last_notice = Some("已取消 Windows Hello 验证，请输入主密码解锁。".to_owned());
            }
            BiometricOutcome::Unavailable => {
                self.biometric_available = false;
                self.biometric_fallback_active = true;
                self.active_method = UnlockMethod::Password;
                self.focus_password_input = true;
                self.last_notice = Some("Windows Hello 当前不可用，请使用主密码解锁。".to_owned());
            }
            BiometricOutcome::LockedOut => {
                self.biometric_fallback_active = true;
                self.active_method = UnlockMethod::Password;
                self.focus_password_input = true;
                self.last_notice =
                    Some("Windows Hello 已暂时锁定，请改用主密码或恢复密钥解锁。".to_owned());
            }
            BiometricOutcome::KeyInvalidated => {
                self.biometric_available = false;
                self.biometric_fallback_active = true;
                self.active_method = UnlockMethod::Password;
                self.focus_password_input = true;
                self.last_notice = Some(
                    "系统生物识别凭据已变更，请使用主密码解锁并重新开启 Windows Hello。".to_owned(),
                );
            }
        }
        true
    }

    pub fn switch_method(&mut self, method: UnlockMethod) {
        if self.biometric_attempt_in_flight {
            // Invalidate any late callback from the superseded biometric request.
            self.active_attempt_token = self.active_attempt_token.wrapping_add(1).max(1);
            self.biometric_attempt_in_flight = false;
        }
        self.should_auto_prompt_biometric = false;
        self.active_method = method;
        self.focus_password_input = matches!(method, UnlockMethod::Password);
    }

    pub fn reset_for_relock(&mut self, biometric_enabled: bool, biometric_available: bool) {
        let next_token = self.active_attempt_token.wrapping_add(1).max(1);
        let can_auto = biometric_enabled && biometric_available;
        self.biometric_available = biometric_available;
        self.biometric_enabled = biometric_enabled;
        self.biometric_attempt_in_flight = false;
        self.active_attempt_token = next_token;
        self.consecutive_biometric_failures = 0;
        self.biometric_fallback_active = false;
        self.active_method = UnlockMethod::Password;
        self.focus_password_input = !can_auto;
        self.should_auto_prompt_biometric = can_auto;
        self.last_notice = None;
    }

    pub fn invalidate_in_flight(&mut self) {
        if self.biometric_attempt_in_flight {
            self.active_attempt_token = self.active_attempt_token.wrapping_add(1).max(1);
            self.biometric_attempt_in_flight = false;
        }
    }
}
