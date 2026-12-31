//! 只把协议中明确列出的错误名、操作名和服务端追踪编号带出 HTTP 层。
use reqwest::StatusCode;
use serde::Serialize;
use serde_json::Value;
use std::borrow::Cow;
use uuid::Uuid;

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SigningRejection {
    pub(crate) code: &'static str,
    // 细分类只供展示，code 始终保留请求状态机返回的错误码。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) diagnostic_code: Option<&'static str>,
    pub(crate) reason: Cow<'static, str>,
    pub(crate) remote_code: String,
    pub(crate) remote_api_code: Option<i64>,
    pub(crate) remote_request_id: Option<Uuid>,
    pub(crate) http_status: u16,
    pub(crate) route: &'static str,
    pub(crate) action: Option<&'static str>,
    pub(crate) platform: Option<&'static str>,
    pub(crate) attempt: u8,
}

impl SigningRejection {
    pub(crate) const STORE_FALLBACK: &'static str = "签名服务无法访问或校验设备存储";
}

// 每次启动只保留一个候选原因；延迟回执及收尾失败不能改写其他登录的结果。
#[derive(Default)]
pub(crate) struct Rejections {
    pub(crate) login_attempt: Option<Uuid>,
    last: Option<SigningRejection>,
}
impl Rejections {
    pub(crate) fn begin(&mut self, id: Uuid) {
        self.login_attempt = Some(id);
        self.last = None;
    }
    pub(super) fn record(&mut self, id: Option<Uuid>, rejection: SigningRejection) {
        if id.is_some() && id == self.login_attempt && rejection.action != Some("close") {
            self.last = Some(rejection);
        }
    }
    pub(crate) fn finish(&mut self, id: Uuid, code: &str) -> Option<SigningRejection> {
        if self.login_attempt != Some(id) {
            return None;
        }
        self.login_attempt = None;
        self.last.take().filter(|r| r.code == code)
    }
}

pub(super) fn platform(path: &str, body: &Value) -> Option<&'static str> {
    if path.starts_with("/api/tong/macos/") {
        Some("macos")
    } else if path.starts_with("/api/tong/v1/contexts") {
        Some("linux")
    } else {
        match body["profile"].as_str() {
            Some(crate::core::PROFILE) => Some("linux"),
            Some(id) if id == crate::core::profile::Profile::Mac.id() => Some("macos"),
            _ => None,
        }
    }
}

/// 只取 Bot 产生的固定操作，不记录 command、原始路径和任何业务参数。
pub(super) fn action(body: &Value) -> Option<&'static str> {
    let name = body["action"]["op"]
        .as_str()
        .or_else(|| body["op"].as_str())
        .or_else(|| body["operation"].as_str())?;
    const ACTIONS: &[&str] = &[
        "connect",
        "connection_reset",
        "identity",
        "login_state",
        "next",
        "dispatched",
        "complete_login",
        "initialize_account",
        "begin_verification",
        "verification_dispatched",
        "complete_verification",
        "begin_recovery",
        "verify_recovery",
        "initialize_recovered_account",
        "cancel",
        "retry",
        "timed_out",
        "complete_report",
        "security_failed",
        "complete_security",
        "cancel_security",
        "report_next",
        "report_complete",
        "complete",
        "close",
        "qr_fetch",
        "qr_poll",
        "a1",
        "key_exchange",
        "easy_login",
        "device_login",
        "password",
        "captcha_continue",
        "new_device",
        "get_salt_list",
        "auth_new_device",
        "query_verify_method",
        "check_verify_type",
        "query_verify_list",
        "submit_verify_uin",
        "get_security_sms",
        "check_security_sms",
    ];
    ACTIONS.iter().copied().find(|&op| op == name)
}

/// Tong.sign 的 X-Request-ID 是标准连字符形式的随机 UUID，不是业务回调的 request_id。
pub(super) fn request_id(headers: &reqwest::header::HeaderMap) -> Option<Uuid> {
    let text = headers.get("x-request-id")?.to_str().ok()?;
    let id = Uuid::parse_str(text).ok()?;
    (text.len() == 36 && id.get_version_num() == 4 && id.get_variant() == uuid::Variant::RFC4122)
        .then_some(id)
}

// 映射和日志白名单共用一个入口。未命中时绝不把远端 message 当作安全标识。
pub(super) fn classify(
    status: StatusCode,
    api: Option<i64>,
    route: &str,
    response: &Value,
) -> (&'static str, Cow<'static, str>, String) {
    let message = response["message"].as_str().unwrap_or_default();
    if let Some((code, reason)) = known(message) {
        // 仅 Linux 创建上下文的存储 I/O 故障有分步诊断，不据此改变错误分类。
        let reason = if (route, status.as_u16(), api, message)
            == ("create-context", 503, Some(1503), "STATE_IO")
            && let Some(detail) = storage_reason(&response["storage"])
        {
            Cow::Owned(detail)
        } else {
            Cow::Borrowed(reason)
        };
        return (code, reason, message.to_owned());
    }
    let (code, reason) = match status {
        _ if route == "healthz" && (status.is_server_error() || status.as_u16() == 429) => {
            ("SIGNING_SERVER_DISCONNECTED", "签名服务健康检查暂不可用")
        }
        StatusCode::UNAUTHORIZED => ("SIGNING_UNAUTHORIZED", "签名服务认证失败"),
        StatusCode::NOT_FOUND => ("SIGNING_CONTEXT_EXPIRED", "找不到签名上下文或句柄"),
        StatusCode::TOO_MANY_REQUESTS => ("SIGNING_RESOURCE_EXHAUSTED", "签名服务限制了请求"),
        _ if matches!(status.as_u16(), 502..=504) => (
            "SIGNING_HTTP_OUTCOME_UNKNOWN",
            "签名服务或网关暂不可用，执行结果未知",
        ),
        _ if status.is_server_error() && api.is_none() => (
            "SIGNING_HTTP_OUTCOME_UNKNOWN",
            "签名服务未返回有效业务码，执行结果未知",
        ),
        _ => (
            "SIGNING_REMOTE_REJECTED",
            match (status.as_u16(), api) {
                (400, Some(1001)) => "签名服务拒绝了请求参数，具体原因未识别",
                (409, Some(1409)) => "签名请求状态或绑定冲突，具体原因未识别",
                (409, Some(2409)) => "签名核心拒绝了请求，具体原因未识别",
                _ => "签名服务拒绝了请求，具体原因未识别",
            },
        ),
    };
    (code, reason.into(), "UNRECOGNIZED_REMOTE_ERROR".into())
}

// 对照 Tong.sign 的 StoreOperation 和 StoreDiagnostic，仅拼接本地文案。
// 不截取或规范化远端字段，避免把带额外内容的值当作已知标识。
fn storage_reason(storage: &Value) -> Option<String> {
    let operation = storage["operation"].as_str()?;
    let step = match operation {
        "resolve_path" => "解析设备存储路径",
        "create_directory" => "创建设备目录",
        "set_directory_permissions" => "设置设备目录权限",
        "canonicalize_directory" => "确认设备目录实际路径",
        "open_lock" => "打开设备锁文件",
        "acquire_lock" => "获取设备文件锁",
        "truncate_lock" => "清空设备锁文件",
        "write_lock" => "写入设备锁文件",
        "sync_lock" => "同步设备锁文件",
        "open_file" => "打开设备绑定文件",
        "inspect_file" => "获取设备绑定文件信息",
        "read_file" => "读取设备绑定文件",
        "create_temp" => "创建设备绑定临时文件",
        "write_temp" => "写入设备绑定临时文件",
        "sync_temp" => "同步设备绑定临时文件",
        "replace_file" => "替换设备绑定文件",
        "open_directory" => "打开设备目录",
        "sync_directory" => "同步设备目录",
        _ => return None,
    };
    let advice = match storage["reason"].as_str() {
        Some("permission_denied") if operation == "set_directory_permissions" => {
            "权限不足，请检查签名服务运行用户是否为设备目录的所有者，以及挂载卷是否允许修改权限。"
        }
        Some("permission_denied") => "权限不足，请检查签名服务对设备目录及文件的访问权限。",
        Some("read_only_filesystem") => "文件系统只读，请检查签名服务状态卷的挂载模式。",
        Some("storage_full") => "存储空间不足，请检查签名服务状态卷的剩余空间和可用 inode。",
        Some("quota_exceeded") => "存储配额已用尽，请检查签名服务状态卷的磁盘配额。",
        Some("not_found") => "找不到存储路径，请检查签名服务的状态卷是否已挂载。",
        Some("path_conflict") => "存储路径冲突，请检查签名服务状态卷中是否存在同名文件或目录。",
        Some("unsupported") => "文件系统不支持此操作，请检查签名服务状态卷的文件系统类型。",
        Some("invalid_input") => "文件系统拒绝了操作参数，请检查签名服务的存储路径和挂载方式。",
        Some("resource_busy") => "存储资源正忙，请检查签名服务器上的文件占用情况。",
        Some("io_error") => "文件系统操作异常，请检查签名服务的状态卷及系统磁盘日志。",
        _ => "具体原因未识别，请检查签名服务的状态卷及系统磁盘日志。",
    };
    Some(format!("{step}失败：{advice}"))
}

fn known(message: &str) -> Option<(&'static str, &'static str)> {
    Some(match message {
        "HTTP_OUTCOME_UNKNOWN_RECONCILE_SAME_KEY" => {
            ("SIGNING_HTTP_OUTCOME_UNKNOWN", "签名执行结果待核对")
        }
        "OWNER_TASK_FAILED" => (
            "SIGNING_HTTP_OUTCOME_UNKNOWN",
            "签名服务后台任务失败，执行结果未知",
        ),
        "IDEMPOTENCY_CONFLICT" => ("SIGNING_IDEMPOTENCY_CONFLICT", "同一幂等键对应了不同请求"),
        "GENERATION_MISMATCH" | "GENERATION_OR_CONNECTION_MISMATCH" => {
            ("SIGNING_GENERATION_MISMATCH", "签名上下文或连接代次不匹配")
        }
        "CONNECTION_MISMATCH"
        | "CALLBACK_BINDING_MISMATCH"
        | "TRANSPORT_UIN_MISMATCH"
        | "SIGN_CALLBACK_MISMATCH" => ("SIGNING_CALLBACK_BINDING", "连接、账号或回调绑定不一致"),
        "TRANSPORT_SEQUENCE_REUSED"
        | "CONNECTION_OR_SEQUENCE_INVALID"
        | "SEQUENCE_ALREADY_USED" => ("SIGNING_SEQUENCE_REUSED", "连接或请求序号无效，可能已使用"),
        "CONTEXT_CLOSED" | "CONTEXT_OR_HANDLE_NOT_FOUND" => {
            ("SIGNING_CONTEXT_EXPIRED", "签名上下文已关闭或句柄不存在")
        }
        "LOGIN_CHALLENGE_EXPIRED" => ("LOGIN_CHALLENGE_EXPIRED", "登录验证已过期"),
        "RESOURCE_LIMIT" => ("SIGNING_RESOURCE_EXHAUSTED", "签名服务资源不足"),
        "UNAUTHORIZED" | "ACCESS_TOKEN_INVALID" => ("SIGNING_UNAUTHORIZED", "签名服务访问密钥无效"),
        "ACCOUNT_QUOTA_REQUIRED" => ("SIGNING_QUOTA_REQUIRED", "签名密钥尚未申请账号额度"),
        "ACCOUNT_QUOTA_EXCEEDED" => ("SIGNING_QUOTA_EXCEEDED", "签名账号额度已用完"),
        "ACCOUNT_REVOKED" => ("SIGNING_ACCOUNT_REVOKED", "签名账号授权已撤销"),
        "ACCOUNT_IDENTITY_REQUIRED" => ("SIGNING_IDENTITY_REQUIRED", "签名前需要确认账号身份"),
        "SECURITY_REQUEST_NOT_DUE" => ("SECURITY_REQUEST_NOT_DUE", "尚未到安全请求时间"),
        "ACCOUNT_STAGE_REQUIRED" => ("TONG_SIGN_FRESH_QR_REQUIRED", "签名服务尚未进入账号阶段"),
        "DEVICE_OWNER_BUSY" | "DEVICE_SIGNING_BUSY" => {
            ("SIGNING_DEVICE_BUSY", "设备签名上下文已被占用")
        }
        "SESSION_STORE_BUSY" | "MACOS_STORE_BUSY" => {
            ("SIGNING_DEVICE_STORE_BUSY", "设备状态存储已被锁定")
        }
        "SIGN_STORE_BINDING" | "MACOS_DEVICE_BINDING_INVALID" => {
            ("SIGNING_DEVICE_BINDING_MISMATCH", "签名设备绑定不匹配")
        }
        "RECOVERY_BINDING_MISMATCH" => ("SIGNING_RECOVERY_BINDING_MISMATCH", "签名恢复绑定不匹配"),
        "RECOVERY_EXPIRED" => ("SIGNING_RECOVERY_EXPIRED", "签名恢复已过期"),
        "RECOVERY_STATE"
        | "SESSION_VERIFICATION_REQUIRED"
        | "RECOVERY_INITIALIZATION_REQUIRED"
        | "RECOVERY_REQUIRES_FRESH_LOGIN_SDK" => {
            ("SIGNING_RECOVERY_STATE", "签名会话未完成恢复验证或初始化")
        }
        "SIGNING_PLATFORM_UNSUPPORTED"
        | "TOKEN_SOURCE_PLATFORM"
        | "MACOS_PROFILE_REQUIRES_LINUX_X64"
        | "MACOS_SIGNING_NOT_IMPLEMENTED"
        | "PROFILE_UNSUPPORTED" => ("SIGN_PROFILE_UNAVAILABLE", "签名服务不支持当前平台或版本"),
        "SECURITY_ECDSA_REJECTED" => ("SECURITY_ECDSA_REJECTED", "安全响应签名未通过校验"),
        "SECURITY_GCM_AUTHENTICATION" | "SECURITY_GCM_REJECTED" => {
            ("SECURITY_GCM_AUTHENTICATION", "安全响应认证失败")
        }
        "MACOS_AUTHENTICATED_TOKEN_UNAVAILABLE"
        | "SECURITY_AUTHENTICATED_TOKEN_UNAVAILABLE"
        | "AUTHENTICATED_TOKEN_REQUIRED" => (
            "SECURITY_AUTHENTICATED_TOKEN_UNAVAILABLE",
            "缺少有效的已认证签名令牌",
        ),
        "JSON_INVALID" | "JSON_CONTENT_TYPE_REQUIRED" | "CONTENT_ENCODING_UNSUPPORTED" => {
            ("SIGNING_PROTOCOL_UNSUPPORTED", "签名请求格式或内容类型无效")
        }
        "CONTEXT_AND_IDEMPOTENCY_HEADERS_REQUIRED" | "HEADER_ID_INVALID" => (
            "SIGNING_HEADERS_INVALID",
            "签名上下文或幂等请求头缺失或无效",
        ),
        "CONTEXT_PROFILE_MISMATCH" | "QUA_MISMATCH" => {
            ("SIGNING_PROFILE_MISMATCH", "客户端版本与签名上下文不一致")
        }
        "REQUEST_TOO_LARGE"
        | "HEX_INVALID_OR_TOO_LONG"
        | "BODY_HASH_INVALID"
        | "SIGN_INPUT_INVALID"
        | "SIGN_METADATA_INVALID" => ("SIGNING_INPUT_INVALID", "签名正文格式、长度或摘要无效"),
        "COMMAND_INVALID" | "MACOS_COMMAND_INVALID" | "MACOS_COMMAND_BYPASS" => {
            ("SIGNING_COMMAND_INVALID", "当前命令不适用于该签名接口")
        }
        "OPERATION_COMMAND_MISMATCH" | "MACOS_LOGIN_OPERATION_UNSUPPORTED" => (
            "SIGNING_OPERATION_MISMATCH",
            "登录操作与签名命令不匹配或不受支持",
        ),
        "BINDING_INVALID" | "REQUEST_BINDING_MISMATCH" | "REQUEST_BINDING_REQUIRED_OR_CONSUMED" => {
            ("SIGNING_REQUEST_BINDING", "签名请求绑定无效、缺失或已使用")
        }
        "SIGN_IDENTITY_MISMATCH"
        | "SIGN_IDENTITY_INVALID"
        | "SDK_ACCOUNT_BINDING"
        | "MACOS_TOKEN_IDENTITY_MISMATCH"
        | "MACOS_IDENTITY_BINDING_INVALID"
        | "LOGIN_CONFIRMED_ACCOUNT_MISMATCH" => {
            ("SIGNING_IDENTITY_MISMATCH", "签名身份与当前账号不匹配")
        }
        "GUID_INVALID" | "DEVICE_INVALID" => ("SIGNING_DEVICE_INVALID", "签名设备标识无效"),
        "SEQUENCE_OUT_OF_RANGE" => ("SIGNING_SEQUENCE_INVALID", "签名请求序号超出范围"),
        "SIGNING_PENDING_REQUEST"
        | "SIGN_BINDING_ALREADY_PENDING"
        | "LOGIN_REQUEST_PENDING"
        | "SECURITY_RESPONSE_PENDING"
        | "VERIFICATION_PENDING"
        | "SDK_REINIT_WITH_PENDING" => ("SIGNING_PENDING_REQUEST", "仍有签名请求等待处理"),
        "CONNECTION_CHANGE_REQUIRES_RESOLUTION_OR_CANCEL" | "SECURITY_RESET_WITH_PENDING" => {
            ("SIGNING_PENDING_REQUEST", "切换连接前需要处理未完成的请求")
        }
        "LOGIN_SUCCESS_REQUIRED" => ("SIGNING_LOGIN_REQUIRED", "签名服务尚未确认登录成功"),
        "LOGIN_OPERATION_OUT_OF_ORDER"
        | "LOGIN_ALREADY_COMPLETE"
        | "LOGIN_OUTCOME_MISMATCH"
        | "LOGIN_RETRY_REQUIRED"
        | "LOGIN_RETRY_REQUIRES_STOP"
        | "LOGIN_SWITCH_REQUIRES_STOP" => ("SIGNING_LOGIN_STATE", "登录操作与签名服务当前阶段不符"),
        "VERIFICATION_OUT_OF_ORDER"
        | "VERIFICATION_OUTCOME_MISMATCH"
        | "VERIFICATION_EXTERNAL_EXCHANGE" => (
            "SIGNING_VERIFICATION_STATE",
            "验证操作与签名服务当前阶段不符",
        ),
        "SECURITY_REQUEST_REQUIRED"
        | "SECURITY_DISPATCH_REQUIRED"
        | "SIGN_ALREADY_DISPATCHED"
        | "SIGN_NOT_DISPATCHED"
        | "MACOS_OWNED_SECURITY_REQUEST_REQUIRED" => {
            ("SIGNING_DISPATCH_STATE", "签名请求派发状态不匹配")
        }
        "MACOS_SUBMISSION_STALE" | "MACOS_REQUEST_FOREIGN_OR_STALE" | "MACOS_RESPONSE_STALE" => {
            ("SIGNING_TASK_STALE", "签名任务已失效或不属于当前会话")
        }
        "MACOS_COMPLETION_KIND_MISMATCH"
        | "MACOS_HOST_FAILURE_REQUIRED"
        | "SECURITY_FAILURE_REQUIRED"
        | "CALLBACK_FAILED"
        | "O3_HANDLE_REQUIRED" => ("SIGNING_COMPLETION_INVALID", "签名任务回执类型或状态不匹配"),
        "CONTEXT_FAILED" | "CONTEXT_EXPIRED" | "SESSION_CLOSED" => {
            ("SIGNING_CONTEXT_INVALID", "签名上下文已失效")
        }
        "GENERATION_EXHAUSTED"
        | "SIGN_GENERATION_EXHAUSTED"
        | "LIFECYCLE_EXHAUSTED"
        | "SIGN_REQUEST_ID_EXHAUSTED" => (
            "SIGNING_LIFECYCLE_EXHAUSTED",
            "签名上下文已达到生命周期上限",
        ),
        "SECURITY_REMOTE_ERROR"
        | "SECURITY_TOKEN_INVALID"
        | "SECURITY_RESPONSE_CONTEXT"
        | "TOKEN_RESPONSE_DELIVERY_REJECTED" => {
            ("SIGNING_SECURITY_RESPONSE", "安全服务返回错误或响应无效")
        }
        "STATE_IO"
        | "STATE_NAME_INVALID"
        | "STATE_SIZE_LIMIT"
        | "STATE_SYMLINK"
        | "PRIVATE_PATH_REQUIRED"
        | "MACOS_STORE_AUTHENTICATION"
        | "MACOS_STORE_CORRUPT"
        | "MACOS_STORE_DIRECTORY"
        | "MACOS_STORE_ENCODING"
        | "MACOS_STORE_KEY_INVALID"
        | "MACOS_STORE_KEY_MISSING"
        | "MACOS_STORE_LOCK"
        | "MACOS_STORE_LOCK_TYPE"
        | "MACOS_STORE_PERMISSIONS"
        | "MACOS_STORE_READ"
        | "MACOS_STORE_SEAL"
        | "MACOS_STORE_UNAVAILABLE"
        | "MACOS_STORE_VERSION"
        | "MACOS_STORE_WRITE" => ("SIGNING_STORE_ERROR", SigningRejection::STORE_FALLBACK),
        "USER_STORAGE_UNAVAILABLE" | "USER_TASK_FAILED" => {
            ("SIGNING_USER_SERVICE_ERROR", "签名服务无法读取用户授权状态")
        }
        "SERVICE_SHUTTING_DOWN" => ("SIGNING_SERVICE_STOPPING", "签名服务正在关闭"),
        "PRESENCE_IDENTITY_REQUIRED" => ("SIGNING_PRESENCE_IDENTITY", "签名服务尚未确认在线身份"),
        _ => return None,
    })
}

#[cfg(test)]
mod tests;
