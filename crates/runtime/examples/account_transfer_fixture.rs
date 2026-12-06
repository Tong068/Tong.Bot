//! Offline-only synthetic fixture for cross-platform migration acceptance. Never log in.
use tong_runtime::{
    core::{self, codec},
    device::Device,
    store::Store,
    transfer::{AccountData, FORMAT, encrypt},
};
fn main() {
    let path = std::env::args()
        .nth(1)
        .expect("private fixture directory required");
    let store = Store::acquire(std::path::Path::new(&path)).unwrap();
    let device = Device::generate("synthetic-kernel").unwrap();
    let key = hex::encode([9u8; 16]);
    let uid = hex::encode(codec::bytes(
        9,
        codec::bytes(11, codec::bytes(1, "u_synthetic")),
    ));
    let session = serde_json::json!({"schema":1,"format":"Tong/session/v1","profile":core::PROFILE,"phase":"tickets-issued","deviceId":device.device_id,"deviceName":device.device_name,"ssoAppId":537403759,"uin":"12345678","authenticated":false,"registered":false,"d2":"01","d2Key":key,"tgt":"02","ticketTlvs":{"323":"01","773":key,"266":"02","1347":uid},"outerTlvs":{},"signingMode":2});
    let data = AccountData {
        format: FORMAT.into(),
        transfer_id: uuid::Uuid::new_v4().to_string(),
        exported_at: core::clock_micros().unwrap() / 1000,
        source_stopped: true,
        uin: "12345678".into(),
        label: "迁移验收（合成数据，不登录）".into(),
        device_json: serde_json::to_string(&device).unwrap(),
        session_json: serde_json::to_string_pretty(&session).unwrap(),
    };
    let bundle = encrypt(&data, "synthetic-transfer-password").unwrap();
    store
        .write(
            "synthetic.tongaccount",
            &serde_json::to_vec(&bundle).unwrap(),
        )
        .unwrap();
    store
        .write("device.json", data.device_json.as_bytes())
        .unwrap();
    store
        .write("session-state.json", data.session_json.as_bytes())
        .unwrap();
    println!("Synthetic migration fixture created; never use it for QQ login.");
}
