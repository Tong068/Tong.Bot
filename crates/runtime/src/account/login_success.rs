//! Durable proof of a completed login, separate from issued/restorable tickets.
use super::*;

const FILE: &str = "login-success.json";

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Proof {
    version: u32,
    uin: String,
    profile: String,
    device_id: String,
    device_name: String,
}

pub(crate) fn verified(root: &std::path::Path, session: &Session) -> Result<bool> {
    let Some(bytes) = crate::store::read_private(root, FILE)? else {
        return Ok(session.verified_at.is_some());
    };
    let proof: Proof = serde_json::from_slice(&bytes).map_err(|_| Error {
        code: "ACCOUNT_LOGIN_STATE_INVALID",
    })?;
    check(proof.version == 1, "ACCOUNT_LOGIN_STATE_INVALID")?;
    check(
        proof.uin == session.uin
            && proof.profile == session.profile
            && proof.device_id == session.device_id
            && proof.device_name == session.device_name,
        "SESSION_BINDING_MISMATCH",
    )?;
    Ok(true)
}

pub(crate) fn record(store: &Store, session: &Session) -> Result<()> {
    // 复用成功记录的修改时间，保持旧文件格式；已有有效证明时，刷新失败不影响上线。
    let existing = verified(&store.root, session)?;
    let result = store.write(
        FILE,
        &serde_json::to_vec(&Proof {
            version: 1,
            uin: session.uin.clone(),
            profile: session.profile.clone(),
            device_id: session.device_id.clone(),
            device_name: session.device_name.clone(),
        })
        .unwrap(),
    );
    if existing && let Err(error) = &result {
        tracing::warn!(operation = "login-time", code = error.code);
        return Ok(());
    }
    result
}
