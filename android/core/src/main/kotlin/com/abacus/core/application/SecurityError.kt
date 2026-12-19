package com.abacus.core.application

class SecurityServiceException(
    val reason: Reason,
    message: String = reason.userMessage,
    cause: Throwable? = null,
) : RuntimeException(message, cause) {
    enum class Reason(val userMessage: String) {
        INVALID_RECOVERY_KEY("恢复密钥格式或校验码不正确"),
        PASSWORD_TOO_SHORT("密码至少需要 8 个字符"),
        RECOVERY_CONFIRMATION_REQUIRED("请先保存并确认恢复密钥"),
        UNSUPPORTED_ENVELOPE("安全信封版本不受支持"),
        KEYSTORE_ERROR("无法访问本机安全密钥，请重试或使用密码"),
        BIOMETRIC_UNAVAILABLE("生物识别不可用，请使用密码或恢复密钥"),
        BIOMETRIC_AUTHENTICATION_FAILED("生物识别认证未通过，请重试或使用应用密码"),
        INVALID_GENERATION("账本代指针损坏，未打开数据库"),
        INVALID_BACKUP("备份损坏、被修改或密码不正确"),
        UNSUPPORTED_SCHEMA("此账本版本不兼容，无法降级打开"),
        VALIDATION_FAILED("账本完整性校验失败"),
        BACKUP_CREDENTIALS_REQUIRED("请设置专用备份密码并选择目录"),
        DIRECTORY_UNAVAILABLE("备份目录不可用，请重新选择或连接存储设备"),
        OPERATION_CANCELLED("操作已取消，账本保持锁定"),
        IO_FAILURE("文件写入失败，原账本和已有备份已保留"),
    }

    val errorCode: LedgerErrorCode?
        get() = when (reason) {
            Reason.INVALID_BACKUP,
            Reason.UNSUPPORTED_SCHEMA -> LedgerErrorCode.BACKUP_INCOMPATIBLE
            else -> null
        }
}
