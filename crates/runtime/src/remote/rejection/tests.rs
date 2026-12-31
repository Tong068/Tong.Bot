use super::*;
use serde_json::json;

fn store_reason(response: Value) -> Cow<'static, str> {
    let (code, reason, remote) = classify(
        StatusCode::SERVICE_UNAVAILABLE,
        Some(1503),
        "create-context",
        &response,
    );
    assert_eq!(code, "SIGNING_STORE_ERROR");
    assert_eq!(remote, "STATE_IO");
    reason
}

#[test]
fn storage_steps_and_causes_match_tong_sign() {
    for (operation, step) in [
        ("resolve_path", "解析设备存储路径"),
        ("create_directory", "创建设备目录"),
        ("set_directory_permissions", "设置设备目录权限"),
        ("canonicalize_directory", "确认设备目录实际路径"),
        ("open_lock", "打开设备锁文件"),
        ("acquire_lock", "获取设备文件锁"),
        ("truncate_lock", "清空设备锁文件"),
        ("write_lock", "写入设备锁文件"),
        ("sync_lock", "同步设备锁文件"),
        ("open_file", "打开设备绑定文件"),
        ("inspect_file", "获取设备绑定文件信息"),
        ("read_file", "读取设备绑定文件"),
        ("create_temp", "创建设备绑定临时文件"),
        ("write_temp", "写入设备绑定临时文件"),
        ("sync_temp", "同步设备绑定临时文件"),
        ("replace_file", "替换设备绑定文件"),
        ("open_directory", "打开设备目录"),
        ("sync_directory", "同步设备目录"),
    ] {
        for (reason, clue) in [
            ("permission_denied", "权限不足"),
            ("read_only_filesystem", "挂载模式"),
            ("storage_full", "可用 inode"),
            ("quota_exceeded", "磁盘配额"),
            ("not_found", "是否已挂载"),
            ("path_conflict", "同名文件或目录"),
            ("unsupported", "文件系统类型"),
            ("invalid_input", "操作参数"),
            ("resource_busy", "文件占用"),
            ("io_error", "文件系统操作异常"),
        ] {
            let detail = store_reason(json!({"message":"STATE_IO",
                "storage":{"operation":operation,"reason":reason}}));
            assert!(detail.starts_with(&format!("{step}失败：")));
            assert!(detail.contains(clue) && detail.contains("签名服务"));
            if reason == "permission_denied" {
                if operation == "set_directory_permissions" {
                    assert!(detail.contains("所有者") && detail.contains("允许修改权限"));
                } else {
                    assert!(detail.contains("访问权限") && !detail.contains("所有者"));
                }
            }
        }
    }
}

#[test]
fn storage_fields_fail_closed_without_echoing_remote_text() {
    let legacy = store_reason(json!({"message":"STATE_IO"}));
    assert_eq!(legacy, "签名服务无法访问或校验设备存储");
    let long = "private-text".repeat(8192);
    for storage in [
        Value::Null,
        json!(42),
        json!("private-text"),
        json!([{"operation":"open_lock"}]),
        json!({"reason":"permission_denied"}),
        json!({"operation":false}),
        json!({"operation":"private-text","reason":"storage_full"}),
        json!({"operation":format!("open_lock{long}")}),
    ] {
        let detail = store_reason(json!({"message":"STATE_IO","storage":storage,"hint":long}));
        assert_eq!(detail, legacy);
    }
    let unknown = store_reason(json!({"message":"STATE_IO","storage":{"operation":"open_lock"}}));
    assert!(unknown.starts_with("打开设备锁文件失败：具体原因未识别"));
    for reason in [
        Value::Null,
        json!({"text":"private-text"}),
        json!("private-text\n伪造日志"),
        json!(format!("permission_denied{long}")),
    ] {
        let detail = store_reason(json!({"message":"STATE_IO","hint":long,
            "storage":{"operation":"open_lock","reason":reason}}));
        assert_eq!(detail, unknown);
    }
}

#[test]
fn storage_never_overrides_other_rejections() {
    let mut body = json!({"message":"STATE_IO",
        "storage":{"operation":"open_lock","reason":"permission_denied"}});
    let unavailable = StatusCode::SERVICE_UNAVAILABLE;
    for (status, api, route) in [
        (StatusCode::CONFLICT, Some(1503), "create-context"),
        (unavailable, None, "create-context"),
        (unavailable, Some(2409), "create-context"),
        (unavailable, Some(1503), "context-action"),
        (unavailable, Some(1503), "create-mac-context"),
    ] {
        let (_, reason, _) = classify(status, api, route, &body);
        assert_eq!(reason, SigningRejection::STORE_FALLBACK);
    }
    body["message"] = json!("STATE_SYMLINK");
    let (_, reason, _) = classify(unavailable, Some(1503), "create-context", &body);
    assert_eq!(reason, SigningRejection::STORE_FALLBACK);
    body["message"] = json!("SIGN_STORE_BINDING");
    let (code, reason, _) = classify(StatusCode::CONFLICT, Some(2409), "create-context", &body);
    assert_eq!(code, "SIGNING_DEVICE_BINDING_MISMATCH");
    assert_eq!(reason, "签名设备绑定不匹配");
}
