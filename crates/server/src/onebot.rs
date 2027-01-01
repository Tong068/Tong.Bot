use super::*;
use futures_util::{StreamExt, stream::BoxStream};
use std::{collections::HashMap, sync::LazyLock};
use tong_runtime::roster::{Kind, Snapshot};
use tong_runtime::{account::Account, manager::Record, messages};
// One 8 MiB inline media item plus base64 and JSON overhead. Larger inputs use uploads.
pub(super) const ACTION_BODY_BYTES: usize = 12 * 1024 * 1024;
pub(super) const ACTION_TIMEOUT_SECONDS: u64 = 300;
mod album;
mod album_upload;
mod collection;
mod custom_face;
mod extra;
mod feed_content;
mod file_upload;
mod flash;
mod flash_download;
mod flash_upload;
mod forward;
mod friend_dress;
mod friend_pages;
mod group_admin;
mod group_file;
mod group_info;
mod group_web;
mod highway;
mod history;
mod interactions;
mod legacy;
#[cfg(test)]
mod live_reads;
mod media;
mod message_ops;
mod misc;
mod music;
mod operations;
mod owner_actions;
mod packet;
mod pagination;
mod profile;
mod profile_like;
mod progress;
mod queries;
mod quick;
mod qzone;
mod qzone_feeds;
mod qzone_public;
mod reactions;
mod requests;
mod resources;
mod single_use;
mod transcode;
mod video;
mod web;
#[cfg(feature = "synthetic-peer")]
pub(super) use history::prepare as profile_history;

#[derive(Clone, Copy, Debug)]
enum Handler {
    Version,
    Status,
    OnlineClients,
    Login,
    Capability,
    Get,
    GroupList,
    GroupInfo,
    Friends,
    FriendCategories,
    Members,
    MemberInfo,
    ObservedUser,
    QuickReply,
    GroupHistory,
    FriendHistory,
    GroupSend,
    PrivateSend,
    Send,
    TestStream,
    Download,
    Upload,
    Clean,
    CleanCache,
    Packet,
    SsoAction,
    MessageAction,
    GroupAdmin,
    GroupFile,
    GroupRequest,
    Forward,
    Queries,
    Web,
    Qzone,
    QzonePublic,
    QzoneFeeds,
    GroupWeb,
    Album,
    Flash,
    ProfileLike,
    Misc,
    Resource,
    Extra,
    FileUpload,
    Owner,
    CustomFace,
    Collection,
    FriendDress,
    FlashDownload,
    FlashUpload,
    AlbumUpload,
    Interactions,
    Legacy,
    Unsupported,
}
impl Handler {
    fn for_name(name: &str) -> Self {
        match name {
            "check_url_safely"
            | ".get_word_slices"
            | "set_group_anonymous"
            | "set_group_anonymous_ban"
            | "_get_model_show"
            | "_set_model_show" => Self::Legacy,
            "fetch_ptt_text"
            | "get_ai_record"
            | "send_group_ai_record"
            | "recall_poke"
            | "get_msg_emoji_likes" => Self::Interactions,
            "get_collection_list" | "create_collection" => Self::Collection,
            "_get_friend_dress" => Self::FriendDress,
            "get_fileset_id" | "get_flash_file_url" | "download_fileset" => Self::FlashDownload,
            "create_flash_task" => Self::FlashUpload,
            "upload_image_to_qun_album" | "upload_video_to_qun_album" => Self::AlbumUpload,
            "fetch_custom_face"
            | "fetch_custom_face_detail"
            | "add_custom_face"
            | "delete_custom_face"
            | "modify_custom_face"
            | "move_custom_face_to_front"
            | "send_custom_face" => Self::CustomFace,
            "set_restart"
            | "bot_exit"
            | "nc_get_packet_status"
            | "get_recent_contact"
            | "request_decrypt_key" => Self::Owner,
            "upload_group_file" | "upload_private_file" => Self::FileUpload,
            "set_qq_avatar"
            | "set_group_portrait"
            | "share_peer"
            | "send_ark_share"
            | "share_group_ex"
            | "send_group_ark_share"
            | "send_tuwen_ark"
            | "get_group_todo_list" => Self::Extra,
            "get_image" | "get_record" | "get_file" | "download_file" => Self::Resource,
            "get_profile_like" => Self::ProfileLike,
            "get_fileset_info"
            | "get_flash_file_list"
            | "list_filesets"
            | "get_share_link"
            | "delete_flash_file"
            | "rename_flash_file"
            | "send_flash_msg" => Self::Flash,
            "get_group_album_list"
            | "get_qun_album_list"
            | "get_group_album_media_list"
            | "do_group_album_comment"
            | "set_group_album_media_like"
            | "cancel_group_album_media_like"
            | "del_group_album_media" => Self::Album,
            "set_group_sign" | "click_inline_keyboard_button" | "get_mini_app_ark" => Self::Misc,
            "get_qzone_feeds" => Self::QzoneFeeds,
            "_send_group_notice"
            | "_get_group_notice"
            | "_del_group_notice"
            | "get_group_signed_list"
            | "get_group_honor_info"
            | "get_essence_msg_list" => Self::GroupWeb,
            "get_clientkey" | "get_cookies" | "get_credentials" | "get_csrf_token" => Self::Web,
            "get_qzone_profile"
            | "set_qzone_profile"
            | "get_qzone_msg_list"
            | "get_qzone_msg_detail"
            | "send_qzone_msg"
            | "delete_qzone_msg"
            | "set_qzone_msg_right"
            | "like_qzone"
            | "unlike_qzone"
            | "comment_qzone"
            | "set_qzone_ban" => Self::Qzone,
            "get_qzone_home_feeds"
            | "get_qzone_feed_detail"
            | "get_qzone_share_ark"
            | "get_qzone_public_capabilities"
            | "get_qzone_public_feeds"
            | "get_qzone_public_feed_detail"
            | "get_qzone_public_comments"
            | "get_qzone_public_replies"
            | "set_qzone_public_upvote"
            | "set_qzone_public_like"
            | "set_qzone_public_comment_like"
            | "comment_qzone_public_feed"
            | "reply_qzone_public_feed"
            | "delete_qzone_public_comment"
            | "delete_qzone_public_reply"
            | "set_qzone_public_follow"
            | "forward_qzone_public_feed" => Self::QzonePublic,
            "get_version_info" => Self::Version,
            "get_status" => Self::Status,
            "get_online_clients" => Self::OnlineClients,
            "get_login_info" => Self::Login,
            "can_send_image" | "can_send_record" => Self::Capability,
            "get_msg" => Self::Get,
            "get_group_share_link"
            | "get_private_file_url"
            | "trans_group_file"
            | "get_ai_characters"
            | "ocr_image"
            | "get_group_shut_list"
            | "get_rkey"
            | "get_rkey_server"
            | "fetch_sys_faces"
            | "fetch_face_entity"
            | "search_sys_faces"
            | "fetch_super_face_id"
            | "nc_get_user_status"
            | "get_unidirectional_friend_list"
            | "get_doubt_friends_add_request"
            | "set_doubt_friends_add_request" => Self::Queries,
            "get_group_list" => Self::GroupList,
            "get_group_info" | "get_group_info_ex" | "get_group_detail_info" => Self::GroupInfo,
            "get_friend_list" => Self::Friends,
            "get_friends_with_category" => Self::FriendCategories,
            "get_group_member_list" => Self::Members,
            "get_group_member_info" => Self::MemberInfo,
            "get_stranger_info" => Self::ObservedUser,
            ".handle_quick_operation" => Self::QuickReply,
            "get_group_msg_history" => Self::GroupHistory,
            "get_friend_msg_history" => Self::FriendHistory,
            "get_forward_msg"
            | "upload_forward_msg"
            | "upload_foward_msg"
            | "send_forward_msg"
            | "send_group_forward_msg"
            | "send_private_forward_msg"
            | "forward_group_single_msg"
            | "forward_friend_single_msg" => Self::Forward,
            "get_group_system_msg"
            | "set_group_add_request"
            | "get_group_ignored_notifies"
            | "get_group_ignore_add_request" => Self::GroupRequest,
            "get_group_tags"
            | "add_group_tag"
            | "delete_group_tag"
            | "set_group_kick"
            | "set_group_kick_members"
            | "set_group_leave"
            | "set_group_add_option"
            | "set_group_search"
            | "set_group_member_invite_policy"
            | "set_group_new_member_history_visibility"
            | "set_group_member_permissions"
            | "set_group_robot_add_option"
            | "get_group_admin_settings"
            | "set_group_admin_permissions"
            | "set_group_admin_receive_verify"
            | "get_group_admin_permissions" => Self::GroupAdmin,
            "get_group_root_files"
            | "get_group_files_by_folder"
            | "get_group_file_system_info"
            | "get_group_file_url"
            | "delete_group_file"
            | "move_group_file"
            | "rename_group_file"
            | "create_group_file_folder"
            | "delete_group_file_folder"
            | "delete_group_folder"
            | "rename_group_file_folder" => Self::GroupFile,
            "delete_msg"
            | "set_group_reaction"
            | "get_emoji_likes"
            | "fetch_emoji_like"
            | "set_group_todo"
            | "complete_group_todo"
            | "cancel_group_todo"
            | "mark_group_msg_as_read"
            | "mark_private_msg_as_read"
            | "mark_msg_as_read"
            | "_mark_all_as_read"
            | "set_essence_msg"
            | "delete_essence_msg"
            | "set_msg_emoji_like" => Self::MessageAction,
            "send_group_msg" => Self::GroupSend,
            "send_private_msg" => Self::PrivateSend,
            "send_msg" => Self::Send,
            "upload_file_stream" => Self::Upload,
            "clean_stream_temp_file" => Self::Clean,
            "clean_cache" => Self::CleanCache,
            "send_packet" => Self::Packet,
            "delete_friend"
            | "set_friends_category"
            | "set_qq_profile"
            | "set_self_longnick"
            | "set_input_status"
            | "set_online_status"
            | "set_diy_online_status"
            | "translate_en2zh" => Self::SsoAction,
            "send_like" | "set_friend_add_request" | "set_group_remark" | "set_friend_remark" => {
                Self::SsoAction
            }
            "friend_poke"
            | "group_poke"
            | "send_poke"
            | "get_group_at_all_remain"
            | "set_group_name"
            | "set_group_whole_ban"
            | "set_group_ban"
            | "set_group_admin"
            | "set_group_card"
            | "set_group_special_title" => Self::SsoAction,
            "download_file_stream"
            | "download_file_image_stream"
            | "download_file_record_stream" => Self::Download,
            "test_download_stream" => Self::TestStream,
            _ => Self::Unsupported,
        }
    }
    fn coverage(self, name: &str) -> &'static str {
        if matches!(name, "set_group_leave" | "get_image" | "get_record") {
            return "部分支持";
        }
        if matches!(
            name,
            "check_url_safely"
                | ".get_word_slices"
                | "_get_model_show"
                | "get_login_info"
                | "get_profile_like"
                | "get_group_info"
                | "get_group_info_ex"
                | "get_group_detail_info"
                | "send_packet"
                | "send_flash_msg"
                | "get_stranger_info"
                | "get_msg"
                | "get_group_msg_history"
                | "get_friend_msg_history"
                | "get_group_system_msg"
                | "get_group_ignored_notifies"
                | "get_group_ignore_add_request"
                | "download_file_stream"
                | "download_file_image_stream"
                | "download_file_record_stream"
                | "set_group_add_request"
                | "recall_poke"
                | "get_recent_contact"
                | "get_group_member_info"
                | "send_qzone_msg"
                | "comment_qzone"
                | "get_msg_emoji_likes"
                | "get_qzone_feeds"
                | "create_collection"
                | "fetch_ptt_text"
                | "set_group_anonymous"
                | "set_group_anonymous_ban"
                | "_set_model_show"
                | "set_qzone_msg_right"
                | "send_msg"
                | "send_private_msg"
                | "send_group_msg"
                | "upload_forward_msg"
                | "forward_friend_single_msg"
                | "forward_group_single_msg"
                | "send_forward_msg"
                | "send_group_forward_msg"
                | "send_private_forward_msg"
                | "get_forward_msg"
                | ".handle_quick_operation"
        ) {
            return "已实现";
        }
        match self {
            Self::Unsupported => "未支持",
            Self::Legacy
            | Self::Packet
            | Self::Forward
            | Self::GroupRequest
            | Self::GroupInfo
            | Self::MemberInfo
            | Self::ObservedUser
            | Self::QuickReply
            | Self::Download
            | Self::Login
            | Self::Get
            | Self::GroupHistory
            | Self::FriendHistory
            | Self::GroupSend
            | Self::PrivateSend
            | Self::Send => "部分支持",
            _ => "已实现",
        }
    }
}
struct Registry {
    docs: Vec<Value>,
    names: HashMap<String, usize>,
}
/// Keep the published JSON Schema in lockstep with the effective parameters.
/// Local extensions can add or replace parameters without changing the pinned
/// reference action contract, so the input schema must be built after merging.
fn sync_input_schema(doc: &mut Value) {
    let mut schema = doc["inputSchema"].as_object().cloned().unwrap_or_default();
    let existing = doc["inputSchema"]["properties"].as_object();
    let mut properties = serde_json::Map::new();
    let mut required = Vec::new();
    for param in doc["params"].as_array().into_iter().flatten() {
        let Some(name) = param["name"].as_str() else {
            continue;
        };
        let mut property = param["schema"]
            .as_object()
            .cloned()
            .or_else(|| {
                existing
                    .and_then(|values| values.get(name))
                    .and_then(Value::as_object)
                    .cloned()
            })
            .unwrap_or_default();
        if let Some(description) = param["desc"]
            .as_str()
            .or_else(|| param["description"].as_str())
        {
            property.insert("description".into(), description.into());
        }
        if let Some(default) = param.get("default") {
            property.insert("default".into(), default.clone());
        }
        if let Some(role) = param["role"].as_str() {
            property.insert("x-role".into(), role.into());
        }
        properties.insert(name.into(), Value::Object(property));
        if param["required"] == true {
            required.push(Value::String(name.into()));
        }
    }
    schema.insert("type".into(), json!("object"));
    schema.insert("properties".into(), Value::Object(properties));
    if required.is_empty() {
        schema.remove("required");
    } else {
        schema.insert("required".into(), Value::Array(required));
    }
    doc["inputSchema"] = Value::Object(schema);
}
static REGISTRY: LazyLock<Registry> = LazyLock::new(|| {
    let mut docs: Vec<Value> =
        serde_json::from_str(include_str!("../../../docs/onebot-actions.json"))
            .expect("compiled OneBot catalog");
    let extensions: HashMap<String, Value> =
        serde_json::from_str(include_str!("../../../docs/onebot-local-extensions.json"))
            .expect("compiled local implementation contracts");
    let mut names = HashMap::new();
    for (index, doc) in docs.iter_mut().enumerate() {
        let name = doc["name"].as_str().unwrap().to_owned();
        let handler = Handler::for_name(&name);
        if let Some(extension) = extensions.get(&name) {
            doc["referenceContract"] =
                json!({"params":doc["params"],"returnsSchema":doc["returnsSchema"]});
            doc["implementationContract"] = extension.clone();
            if let Some(params) = extension["params"].as_array() {
                if extension["replaceParameters"] == true {
                    doc["params"] = params.clone().into();
                } else {
                    let current = doc["params"].as_array_mut().unwrap();
                    for param in params {
                        if let Some(old) = current.iter_mut().find(|v| v["name"] == param["name"]) {
                            *old = param.clone();
                        } else {
                            current.push(param.clone());
                        }
                    }
                }
            }
            for key in ["summary", "returns", "returnsSchema", "examples"] {
                if let Some(value) = extension.get(key) {
                    doc[key] = value.clone();
                }
            }
            if let Some(properties) = extension["returnsSchemaProperties"].as_object() {
                let schema = &mut doc["returnsSchema"];
                let target = if schema["type"] == "object" {
                    schema["properties"].as_object_mut()
                } else {
                    schema["items"]["properties"].as_object_mut()
                };
                if let Some(target) = target {
                    for (name, schema) in properties {
                        target.insert(name.clone(), schema.clone());
                    }
                }
            }
        }
        sync_input_schema(doc);
        for key in std::iter::once(name.as_str()).chain(
            doc["aliases"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap()),
        ) {
            assert!(
                names.insert(key.to_string(), index).is_none(),
                "duplicate OneBot action"
            );
        }
        doc["implementation"] = format!("{handler:?}").into();
        doc["coverage"] = handler.coverage(&name).into();
        doc["reason"] = reason(&name, doc["category"].as_str().unwrap_or("")).into();
    }
    Registry { docs, names }
});
fn reason(name: &str, category: &str) -> &'static str {
    match name {
        "set_group_leave" => "GROUP_DISMISS_UNSUPPORTED",
        "get_image" | "get_record" => "RESOURCE_FILE_IS_URL_OR_UPLOAD_HANDLE",
        "fetch_ptt_text" => "PTT_INDEXED_SOURCE_SCOPED_CALLBACK_20_SECONDS",
        "recall_poke" => "OBSERVED_OWNER_POKE_GROUP_UID_FALLBACK_OPT_IN",
        "get_msg_emoji_likes" => "OBSERVED_OR_EXPLICIT_REACTION_CODES_ONLY",
        "send_flash_msg" => "FILESET_SHARE_NO_MESSAGE_ID",
        "get_profile_like" => "LIKE_UID_PROFILE_LOOKUP_PAGED_MAX_100",
        "get_status" => "CURRENT_GENERATION_TCP_HEARTBEAT_RECEIVE_HEALTH",
        "get_qzone_feeds" => "SCOPED_HTML_UNKNOWN_VARIANTS_WITH_CONTINUATION",
        "_send_group_notice" => "NOTICE_NORMALIZED_IMAGE_8MIB",
        "_get_group_notice" => "NOTICE_SERVER_CURSOR_WITH_SCOPED_CONTINUATION",
        "send_qzone_msg" | "comment_qzone" => "QZONE_NORMALIZED_IMAGES_OTHER_MEDIA_UNRESTORED",
        "set_qzone_msg_right" => "QZONE_UPDATE_TEXT_IMAGES_ONLY",
        "get_group_info" | "get_group_info_ex" | "get_group_detail_info" => {
            "GROUP_DETAIL_VISIBILITY_AND_LIST_ENRICHMENT"
        }
        "get_group_member_info" => "MEMBER_OPTIONAL_EXTENSIONS_FROM_REMOTE",
        "get_stranger_info" => "PROFILE_OPTIONAL_FIELDS_SERVER_DEPENDENT",
        ".handle_quick_operation" => "INDEXED_MESSAGE_AND_TEMP_FILE_REPLY_LIMITATIONS",
        "send_private_msg" => "TEMP_SESSION_FILES_REQUIRE_FRIEND_ROUTE",
        "get_friend_msg_history" => "REMOTE_PRIVATE_HISTORY_CURSOR_12_PAGES_PER_CALL",
        "get_group_system_msg" | "set_group_add_request" => {
            "PAGED_REQUESTS_WITH_RECEIVED_OWNER_INVITATION_CARDS"
        }
        "download_file_stream" | "download_file_image_stream" | "download_file_record_stream" => {
            "REMOTE_MEDIA_REFRESH_AND_BOUNDED_STREAM"
        }
        "upload_file_stream" => "DISK_BACKED_1536_MIB_1_MIB_CHUNKS",
        "get_login_info" => "NICKNAME_REQUIRES_LOGIN_PROFILE",
        "send_group_msg" => "MULTI_BATCH_RECEIPTS_LEGACY_MEDIA_CONTEXT_REQUIRED",
        "send_msg" => "MULTI_BATCH_RECEIPTS_TEMP_SESSION_FILE_RESTRICTED",
        "get_group_msg_history" => "REMOTE_GROUP_HISTORY_CURSOR_12_WINDOWS_PER_CALL",
        "get_msg" => "REMOTE_LOOKUP_REQUIRES_PEER_AND_QQ_SEQUENCE",
        "get_unidirectional_friend_list" => "REFERENCE_FIRST_99_RAW_ROWS",
        "get_group_ignored_notifies" | "get_group_ignore_add_request" => {
            "FILTERED_REQUEST_PAGE_100_WITH_CURSOR"
        }
        "get_doubt_friends_add_request" => "REQUEST_COUNT_MAX_100_UID_OR_UIN",
        "fetch_emoji_like" | "get_emoji_likes" => {
            "REACTION_1000_USERS_20_PAGES_PER_CALL_WITH_CURSOR"
        }
        "send_packet" => "LIFECYCLE_COMMANDS_REQUIRE_OWNER",
        "request_decrypt_key" => "OWNER_DATABASE_PATH_ONLY",
        "get_recent_contact" => "INFO_SYNC_UNSUPPORTED_SESSION_TYPES",
        "get_forward_msg"
        | "upload_forward_msg"
        | "upload_foward_msg"
        | "send_forward_msg"
        | "send_group_forward_msg"
        | "send_private_forward_msg" => "FORWARD_200_NODES_DEPTH_8_LEGACY_MEDIA_CONTEXT_LIMITS",
        "forward_group_single_msg" | "forward_friend_single_msg" => {
            "SOURCE_INDEX_AND_MEDIA_CONTEXT_REQUIRED"
        }
        "set_group_anonymous" | "set_group_anonymous_ban" => {
            "LEGACY_ANONYMOUS_SERVICE_ACCOUNT_PERMISSION_REQUIRED"
        }
        "_set_model_show" => "LEGACY_VIP_MODEL_DESKTOP_EMPTY_IMEI",
        "create_collection" => "COLLECTION_LINK_LOCATION_OWNER_ONLY",
        _ if !matches!(Handler::for_name(name), Handler::Unsupported) => "",
        n if n.contains("poke") => "POKE_OPERATION_UNAVAILABLE",
        n if n.contains("flash") || n.contains("fileset") => "FLASH_TRANSFER_UNAVAILABLE",
        n if n.contains("emoji") || n.contains("face") => "FACE_CATALOG_UNAVAILABLE",
        n if n.contains("mark") && n.contains("read") => "READ_RECEIPT_UNAVAILABLE",
        n if n.contains("notice") || n.contains("todo") => "GROUP_NOTIFICATION_UNAVAILABLE",
        _ => match category {
            "消息" => "MESSAGE_OPERATION_UNAVAILABLE",
            "群文件" | "流式接口" => "FILE_OPERATION_UNAVAILABLE",
            "好友" | "群信息" => "CONTACT_QUERY_UNAVAILABLE",
            "群管理" => "GROUP_ADMIN_UNAVAILABLE",
            "请求" => "REQUEST_HANDLE_UNAVAILABLE",
            "空间" => "QZONE_UNAVAILABLE",
            "群相册" => "ALBUM_UNAVAILABLE",
            "系统表情" => "FACE_CATALOG_UNAVAILABLE",
            _ => "ACTION_BACKEND_UNAVAILABLE",
        },
    }
}
pub(super) fn catalog() -> Value {
    let mut categories = std::collections::BTreeMap::new();
    for d in &REGISTRY.docs {
        *categories
            .entry(d["category"].as_str().unwrap())
            .or_insert(0) += 1;
    }
    json!({"actions":REGISTRY.docs,"categories":categories.into_iter().map(|(category,count)|json!({ "category":category,"count":count })).collect::<Vec<_>>()})
}
pub(super) fn ok(v: Value) -> Value {
    json!({"status":"ok","retcode":0,"data":v})
}
pub(super) fn failed(code: u16, msg: &str) -> Value {
    json!({"status":"failed","retcode":code,"data":null,"message":msg,"wording":msg})
}
fn integer(v: &Value) -> Option<i64> {
    v.as_i64().or_else(|| v.as_str()?.parse().ok())
}
pub(super) fn number(p: &Value, key: &str, default: Option<i64>) -> Result<i64, Value> {
    match p.get(key) {
        Some(v) => integer(v).ok_or_else(bad),
        None => default.ok_or_else(bad),
    }
}
pub(super) fn boolean(p: &Value, key: &str, default: bool) -> Result<bool, Value> {
    match p.get(key) {
        None => Ok(default),
        Some(Value::Bool(v)) => Ok(*v),
        Some(v) if v == "true" => Ok(true),
        Some(v) if v == "false" => Ok(false),
        _ => Err(bad()),
    }
}
fn bad() -> Value {
    failed(1400, "INVALID_PARAMS")
}
fn id(p: &Value, key: &str) -> Result<i64, Value> {
    let n = number(p, key, None)?;
    if (1..=u32::MAX as i64).contains(&n) {
        Ok(n)
    } else {
        Err(bad())
    }
}
fn from_error(e: Error) -> Value {
    let mut value = failed(100, e.code);
    if e.code == "GROUP_DETAIL_REJECTED" {
        value["delivery"] = "server-rejected".into();
    }
    value
}
fn request_error(e: tong_runtime::transport::RequestError) -> Value {
    let mut result = failed(100, e.code);
    result["delivery"] = json!(e.delivery);
    result
}
fn friend_rows(roster: &core::contacts::FriendRoster, grouped: bool) -> Result<Value, Value> {
    if grouped {
        let mut buckets = HashMap::new();
        for c in &roster.categories {
            buckets.insert(c.id, Vec::new());
        }
        for f in &roster.friends {
            buckets
                .get_mut(&f.category_id)
                .ok_or_else(|| failed(100, "FRIEND_CATEGORY_MISSING"))?
                .push(f);
        }
        return Ok(Value::Array(
            roster
                .categories
                .iter()
                .map(|c| {
                    json!({"categoryId":c.id,"categoryName":c.name,
            "categoryMbCount":c.count,"buddyList":buckets[&c.id]})
                })
                .collect(),
        ));
    }
    let mut rows: Vec<_> = roster.friends.iter().map(|f| json!(f)).collect();
    for (uin, name) in [
        (0x7e000001u32, "我的电脑"),
        (0x7e000002, "我的手机"),
        (0x7e000003, "我的Pad"),
    ] {
        if !roster.friends.iter().any(|f| f.user_id == uin) {
            rows.push(json!({"user_id":uin,"nickname":name,"remark":name}));
        }
    }
    Ok(Value::Array(rows))
}
fn member_row(group: u32, m: &core::contacts::Member, ranges: &[(u32, u32)]) -> Value {
    let mut value = json!({"group_id":group,"user_id":m.user_id,"nickname":m.nickname,"card":m.card,
        "is_robot":ranges.iter().any(|&(min,max)| (min..=max).contains(&m.user_id)),
        "role":m.role,"level":m.level.to_string(),"title":m.title,"join_time":m.join_time,
        "last_sent_time":m.last_sent_time,"shut_up_timestamp":m.shut_up_timestamp});
    if let Some(expiry) = m.title_expire_time {
        value["title_expire_time"] = expiry.into();
    }
    value
}

fn member_list(group: u32, members: &[core::contacts::Member], ranges: &[(u32, u32)]) -> Value {
    Value::Array(
        members
            .iter()
            .map(|member| profile::member_defaults(member_row(group, member, ranges)))
            .collect(),
    )
}

/// The same real, bounded roster lookup used for incoming group messages.
/// Cache misses do not silently omit a readable role on self-sent events.
pub(super) struct MemberIdentity {
    pub nickname: String,
    pub card: String,
    pub role: &'static str,
}
pub(super) async fn member_identity(
    manager: &Manager,
    record: &Record,
    group: u32,
    user: u32,
) -> Option<MemberIdentity> {
    let account = manager.account(Some(record.id)).await.ok()?;
    // This enriches an already-completed send or a supplemental read. Keep
    // the existing short budget rather than delaying an accepted message.
    let snapshot = tokio::time::timeout(Duration::from_secs(2), account.member_roster(group, user))
        .await
        .ok()?
        .ok()?;
    let Snapshot::Members { members, .. } = snapshot.as_ref() else {
        return None;
    };
    members
        .iter()
        .find(|member| member.user_id == user)
        .map(|member| MemberIdentity {
            nickname: member.nickname.clone(),
            card: member.card.clone(),
            role: member.role,
        })
}

/// The local account as an OneBot `sender` for events the owner itself
/// produced: `message_sent` is an extension event, but it keeps the same sender
/// shape as a message event so callers read one schema.
pub(super) async fn local_sender(account: &Account, uin: u32) -> Value {
    let mut sender = json!({"user_id":uin});
    let nickname = account.status().await.login_nickname;
    if let Some(name) = nickname.filter(|name| !name.is_empty()) {
        sender["nickname"] = name.into();
    }
    sender
}
fn merge_group_detail(detail: &Value, base: Option<Value>) -> Result<Value, Value> {
    let nt_max = base
        .as_ref()
        .and_then(|value| value["max_member_count"].as_u64());
    let mut result = base.unwrap_or_else(|| json!({}));
    for (key, value) in detail.as_object().ok_or_else(bad)? {
        result[key] = value.clone();
    }
    // These are the standard response fields. Never substitute an empty name
    // or zero population for a detail response that did not provide them.
    if result["group_name"].as_str().is_none()
        || result["member_count"].as_u64().is_none()
        || result["max_member_count"].as_u64().is_none()
    {
        return Err(failed(100, "GROUP_DETAIL_FIELDS_UNAVAILABLE"));
    }
    let count = result["member_count"].as_u64().unwrap();
    let detail_max = result["max_member_count"].as_u64().unwrap();
    // Prefer the NT list's current tier; do not infer a limit from population.
    let capacity = nt_max
        .filter(|max| *max > 0)
        .map(|max| (max, "nt_group_list"))
        .or_else(|| (detail_max > 0).then_some((detail_max, "group_detail")));
    if let Some((max, source)) = capacity {
        result["max_member_count"] = max.into();
        result["max_member_count_available"] = true.into();
        result["max_member_count_source"] = source.into();
        result["member_count_exceeds_max"] = (count > max).into();
    } else {
        result["max_member_count_available"] = false.into();
    }
    if let Some(group) = result["group_id"].as_u64() {
        result["avatar_url"] = format!("https://p.qlogo.cn/gh/{group}/{group}/0").into();
    }
    if let Some(remark) = result["group_remark"].as_str() {
        result["remark_name"] = remark.to_owned().into();
    }
    Ok(result)
}
fn packet_parameters(p: &Value) -> Result<(&str, Vec<u8>, bool), Value> {
    let command = p["cmd"]
        .as_str()
        .filter(|s| core::sso::valid_command(s))
        .ok_or_else(bad)?;
    let data = operations::string(p, "data", Some(""))?;
    if data.len() > 2 * 1024 * 1024 {
        return Err(bad());
    }
    let body = hex::decode(data).map_err(|_| bad())?;
    let rsp = boolean(p, "rsp", true)?;
    core::sso::ordinary_command(command).map_err(from_error)?;
    Ok((command, body, rsp))
}
fn private_route(handler: Handler, params: &Value) -> Result<bool, Value> {
    let kind = params
        .get("message_type")
        .map(|v| v.as_str().ok_or_else(bad))
        .transpose()?;
    if kind.is_some_and(|v| !matches!(v, "private" | "group"))
        || (matches!(handler, Handler::PrivateSend) && kind == Some("group"))
        || (matches!(handler, Handler::GroupSend) && kind == Some("private"))
    {
        return Err(bad());
    }
    Ok(match handler {
        Handler::PrivateSend => true,
        Handler::GroupSend => false,
        _ => kind.map_or_else(
            || params.get("group_id").is_none_or(|v| v == ""),
            |v| v == "private",
        ),
    })
}
fn unescape(s: &str, param: bool) -> String {
    let text = s.replace("&#91;", "[").replace("&#93;", "]");
    if param {
        text.replace("&#44;", ",").replace("&amp;", "&")
    } else {
        text.replace("&amp;", "&")
    }
}
fn segments(p: &Value) -> Result<Vec<Value>, Value> {
    let literal = boolean(p, "auto_escape", false)?;
    let text = |s: String| json!({"type":"text","data":{"text":s}});
    match &p["message"] {
        Value::Array(v) if v.len() <= 256 => Ok(v.clone()),
        Value::Object(_) => Ok(vec![p["message"].clone()]),
        Value::String(value) if literal => Ok(vec![text(value.clone())]),
        Value::String(value) => {
            let mut rest = value.as_str();
            let mut out = Vec::new();
            while let Some((before, tag)) = rest.split_once("[CQ:") {
                if !before.is_empty() {
                    out.push(text(unescape(before, false)))
                }
                let (args, after) = tag.split_once(']').ok_or_else(bad)?;
                let mut args = args.split(',');
                let name = args.next().unwrap_or("");
                let mut data = serde_json::Map::new();
                for pair in args {
                    let (k, v) = pair.split_once('=').ok_or_else(bad)?;
                    if data.insert(k.into(), unescape(v, true).into()).is_some() {
                        return Err(bad());
                    }
                }
                out.push(json!({"type":name,"data":data}));
                if out.len() > 256 {
                    return Err(bad());
                }
                rest = after;
            }
            if !rest.is_empty() {
                out.push(text(unescape(rest, false)))
            }
            Ok(out)
        }
        _ => Err(bad()),
    }
}
fn normalize_private_mentions(parts: &mut [Value]) -> Result<(), Value> {
    for part in parts {
        if part["type"] != "at" {
            continue;
        }
        // Private chats have no mention metadata; keep the visible text instead.
        let text = if part["data"]["qq"] == "all" {
            "@全体成员 ".to_owned()
        } else {
            format!("@{} ", id(&part["data"], "qq")?)
        };
        *part = json!({"type":"text","data":{"text":text}});
    }
    Ok(())
}
fn forward_nodes(parts: &[Value]) -> Result<Option<Vec<Value>>, Value> {
    if !parts.iter().any(|p| p["type"] == "node") {
        return Ok(None);
    }
    let mut nodes = Vec::new();
    for part in parts {
        if part["type"] == "node" {
            nodes.push(part.clone());
        } else if !(part["type"] == "text" && part["data"]["text"] == "") {
            return Err(failed(100, "FORWARD_NODE_COMBINATION"));
        }
    }
    if nodes.len() > 200 {
        return Err(failed(100, "FORWARD_NODE_LIMIT"));
    }
    Ok(Some(nodes))
}
#[cfg(test)]
#[test]
fn direct_send_recognizes_exclusive_forward_nodes_without_dropping_adjacent_content() {
    let node = json!({"type":"node","data":{"user_id":42,"nickname":"fixture","content":"hello"}});
    for message in [
        node.clone(),
        json!([node.clone()]),
        json!([{"type":"text","data":{"text":""}},node.clone()]),
    ] {
        assert_eq!(
            forward_nodes(&segments(&json!({"message":message})).unwrap()).unwrap(),
            Some(vec![node.clone()])
        );
    }
    let literal = segments(&json!({"message":"[CQ:node,id=7]","auto_escape":true})).unwrap();
    assert!(forward_nodes(&literal).unwrap().is_none());
    for neighbor in [
        json!({"type":"text","data":{"text":" "}}),
        json!({"type":"file","data":{"file":"fixture"}}),
    ] {
        assert_eq!(
            forward_nodes(&[node.clone(), neighbor]).unwrap_err()["wording"],
            "FORWARD_NODE_COMBINATION"
        );
    }
    assert_eq!(
        forward_nodes(&vec![node; 201]).unwrap_err()["wording"],
        "FORWARD_NODE_LIMIT"
    );
}
fn outgoing(
    root: &std::path::Path,
    group: i64,
    parts: &[Value],
    private: bool,
) -> Result<Vec<core::message::OutgoingSegment>, Value> {
    use tong_runtime::core::message::OutgoingSegment as S;
    let mut out = Vec::new();
    for part in parts {
        let d = &part["data"];
        out.push(match part["type"].as_str() {
            Some("forward") => {
                let resource = operations::string(d, "id", None)?;
                if resource.is_empty() || resource.len() > 1024 {
                    return Err(bad());
                }
                let news = d["news"]
                    .as_array()
                    .map(|v| {
                        v.iter()
                            .map(|v| v.as_str().map(str::to_owned).ok_or_else(bad))
                            .collect::<Result<Vec<_>, _>>()
                    })
                    .transpose()?
                    .unwrap_or_default();
                let count = d
                    .get("count")
                    .map(|_| number(d, "count", None).map(|count| count.max(1) as usize))
                    .transpose()?;
                let card = forward::Card::new(d, !private, count)?;
                S::Xml {
                    data: card.xml(resource, &Uuid::new_v4().to_string(), &news),
                    service: 35,
                }
            }
            Some("text") => S::Text(d["text"].as_str().ok_or_else(bad)?.into()),
            Some("json") => S::Json(operations::string(d, "data", None)?.into()),
            Some("xml") => S::Xml {
                data: operations::string(d, "data", None)?.into(),
                service: group_admin::word(d, "service_id", Some(60))? as u32,
            },
            Some("face") => {
                let id = u32::try_from(number(d, "id", None)?).map_err(|_| bad())?;
                if id >= 260 || d.get("resultId").is_some() {
                    return Err(failed(100, "FACE_CATALOG_REQUIRED"));
                }
                S::Face(id)
            }
            Some("at") if d["qq"] == "all" => S::At {
                uin: 0,
                uid: "all".into(),
            },
            Some("at") => {
                let uin = id(d, "qq")? as u32;
                S::At {
                    uin,
                    uid: messages::uid_for(root, uin).map_err(from_error)?,
                }
            }
            Some("reply") => {
                if d.get("seq").is_some() {
                    // Forwarded quotes retain their original wire metadata,
                    // without pretending the source ID belongs to this chat.
                    id(d, "qq")?;
                    group_admin::word(d, "time", None)?;
                    out.push(forward::custom_quote(part, 1, 0)?.ok_or_else(bad)?);
                    continue;
                }
                let original = messages::get(root, number(d, "id", None)?).map_err(from_error)?;
                if private {
                    let peer = original.get("target_id").unwrap_or(&original["user_id"]);
                    if original["message_type"] != "private" || peer != group {
                        return Err(failed(100, "REPLY_PEER_MISMATCH"));
                    }
                } else if original["message_type"] != "group" || original["group_id"] != group {
                    return Err(failed(100, "REPLY_GROUP_MISMATCH"));
                }
                let field =
                    |key: &str| u32::try_from(number(&original, key, None)?).map_err(|_| bad());
                S::Reply {
                    sequence: field(if private {
                        "client_sequence"
                    } else {
                        "message_seq"
                    })?,
                    sender: field("user_id")?,
                    time: field("time")?,
                }
            }
            _ => return Err(failed(100, "OUTGOING_SEGMENT_UNSUPPORTED")),
        });
    }
    Ok(out)
}
fn raw_output(parts: &[Value]) -> String {
    fn escape(value: &str) -> String {
        value
            .replace('&', "&amp;")
            .replace('[', "&#91;")
            .replace(']', "&#93;")
    }
    parts
        .iter()
        .map(|part| {
            let Some(kind) = part["type"].as_str() else {
                return String::new();
            };
            let Some(data) = part["data"].as_object() else {
                return format!("[CQ:{kind}]");
            };
            if kind == "text" {
                return escape(data.get("text").and_then(Value::as_str).unwrap_or(""));
            }
            let mut raw = format!("[CQ:{kind}");
            for (key, value) in data {
                // CQ parameters are scalar. Nested forward/quote messages stay
                // in the structured event; serializing an unrefreshed child
                // here would retain stale URLs in its parent raw_message.
                if value.is_null() || value.is_array() || value.is_object() {
                    continue;
                }
                let value = value
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| value.to_string());
                raw.push_str(&format!(",{key}={}", escape(&value).replace(',', "&#44;")));
            }
            raw.push(']');
            raw
        })
        .collect()
}
fn redact_media(value: &mut Value) {
    if matches!(
        value["type"].as_str(),
        Some("image" | "record" | "video" | "file" | "flash_file")
    ) && let Some(data) = value["data"].as_object_mut()
    {
        data.remove("url");
        data.remove("thumb_url");
        data.remove("base64");
        if data
            .get("file")
            .and_then(Value::as_str)
            .is_some_and(|v| v.contains("://") || v.starts_with("data:"))
        {
            data.insert("file".into(), "[redacted]".into());
        }
    }
    match value {
        Value::Object(map) => {
            for child in map.values_mut() {
                redact_media(child);
            }
        }
        Value::Array(values) => {
            for child in values {
                redact_media(child);
            }
        }
        _ => {}
    }
}
// 离线回退可能遍历较长的群历史，复用有并发上限的阻塞队列，不占用网络线程。
async fn observed_contact(
    root: std::path::PathBuf,
    kind: &'static str,
    group: u32,
    user: u32,
) -> Result<Value, Value> {
    messages::run(root, move |root| {
        messages::observed(root, kind, group.into(), user.into())
    })
    .await
    .map_err(from_error)
}

async fn execute(
    app: &App,
    record: &Record,
    h: Handler,
    doc: &Value,
    p: &Value,
) -> Result<Value, Value> {
    let manager = app.manager.as_ref().unwrap();
    let root = manager.root_for(record);
    let self_id = record.uin.parse::<i64>().map_err(|_| bad())?;
    match h {
        Handler::Interactions => {
            interactions::execute(app, record, doc["name"].as_str().unwrap(), p).await
        }
        Handler::CustomFace => {
            custom_face::execute(app, record, doc["name"].as_str().unwrap(), p).await
        }
        Handler::Legacy => legacy::execute(app, record, doc["name"].as_str().unwrap(), p).await,
        Handler::Collection => {
            collection::execute(app, record, doc["name"].as_str().unwrap(), p).await
        }
        Handler::FriendDress => friend_dress::execute(app, record, p).await,
        Handler::FlashDownload => {
            flash_download::execute(app, record, doc["name"].as_str().unwrap(), p).await
        }
        Handler::FlashUpload => flash_upload::execute(app, record, p).await,
        Handler::AlbumUpload => {
            album_upload::execute(app, record, doc["name"].as_str().unwrap(), p).await
        }
        Handler::Owner => {
            owner_actions::execute(app, record, doc["name"].as_str().unwrap(), p).await
        }
        Handler::FileUpload => {
            file_upload::execute(app, record, doc["name"].as_str().unwrap(), p).await
        }
        Handler::Extra => extra::execute(app, record, doc["name"].as_str().unwrap(), p).await,
        Handler::Resource => {
            resources::execute(app, record, doc["name"].as_str().unwrap(), p).await
        }
        Handler::Forward => forward::execute(app, record, doc["name"].as_str().unwrap(), p).await,
        Handler::Queries => queries::execute(app, record, doc["name"].as_str().unwrap(), p).await,
        Handler::Web => web::execute(app, record, doc["name"].as_str().unwrap(), p).await,
        Handler::Flash => flash::execute(app, record, doc["name"].as_str().unwrap(), p).await,
        Handler::ProfileLike => profile_like::execute(app, record, p).await,
        Handler::Album => album::execute(app, record, doc["name"].as_str().unwrap(), p).await,
        Handler::Misc => misc::execute(app, record, doc["name"].as_str().unwrap(), p).await,
        Handler::Qzone => qzone::execute(app, record, doc["name"].as_str().unwrap(), p).await,
        Handler::QzonePublic => {
            qzone_public::execute(app, record, doc["name"].as_str().unwrap(), p).await
        }
        Handler::GroupWeb => {
            group_web::execute(app, record, doc["name"].as_str().unwrap(), p).await
        }
        Handler::QzoneFeeds => qzone_feeds::execute(app, record, p).await,
        Handler::GroupRequest => {
            requests::execute(app, record, doc["name"].as_str().unwrap(), p).await
        }
        Handler::GroupAdmin => {
            group_admin::execute(app, record, doc["name"].as_str().unwrap(), p).await
        }
        Handler::GroupFile => {
            group_file::execute(app, record, doc["name"].as_str().unwrap(), p).await
        }
        Handler::MessageAction => {
            message_ops::execute(app, record, doc["name"].as_str().unwrap(), p).await
        }
        Handler::SsoAction => {
            operations::execute(app, record, doc["name"].as_str().unwrap(), p).await
        }
        Handler::Packet => {
            packet::execute(p, |command, body| async move {
                let account = manager.account(Some(record.id)).await.map_err(|e| {
                    tong_runtime::transport::RequestError {
                        code: e.code,
                        delivery: tong_runtime::transport::Delivery::NotSent,
                    }
                })?;
                account.request(command, body).await.map(|r| r.body)
            })
            .await
        }
        Handler::Version => Ok(
            json!({"app_name":"Tong","app_version":env!("CARGO_PKG_VERSION"),"protocol_version":"v11"}),
        ),
        Handler::Capability => {
            Ok(json!({"yes":doc["name"]=="can_send_image" || transcode::available()}))
        }
        Handler::Status => Ok(manager.onebot_status(record).await),
        Handler::Login => {
            let status = manager.active_status(record).await;
            profile::login(
                self_id as u32,
                status.as_ref().is_some_and(|s| s.online),
                status.and_then(|s| s.login_nickname),
                || async {
                    let snapshot = manager
                        .roster(
                            record,
                            Kind::Profile(self_id as u32),
                            true,
                            Some(self_id as u32),
                        )
                        .await
                        .map_err(from_error)?;
                    let Snapshot::Detail(profile) = &*snapshot else {
                        unreachable!()
                    };
                    Ok(profile.clone())
                },
            )
            .await
        }
        Handler::OnlineClients => {
            let refresh = boolean(p, "no_cache", false)?;
            let account = manager.account(Some(record.id)).await.map_err(from_error)?;
            let clients = account
                .online_clients(refresh)
                .await
                .map_err(|e| failed(100, e.code))?;
            Ok(json!({"clients": clients}))
        }
        Handler::Get => {
            let mut message = if p.get("message_seq").is_some() || p.get("nt_sequence").is_some() {
                history::single(app, record, p).await?
            } else {
                let target = history::local_target(p)?;
                let message =
                    messages::get(&root, number(p, "message_id", None)?).map_err(from_error)?;
                history::check_local_target(&message, target, &record.uin)?;
                message
            };
            resources::refresh_query_message(app, record, &mut message).await;
            Ok(message)
        }
        Handler::GroupInfo => group_info::execute(app, record, p).await,
        Handler::GroupList => {
            let refresh = boolean(p, "no_cache", false)?;
            let roster = manager
                .roster(record, Kind::Groups, refresh, None)
                .await
                .map_err(from_error)?;
            let Snapshot::Groups(groups) = &*roster else {
                unreachable!("group roster requested")
            };
            Ok(json!(groups))
        }
        Handler::Friends | Handler::FriendCategories => {
            if boolean(p, "paged", false)? || p.get("cursor").is_some() {
                return friend_pages::execute(
                    app,
                    record,
                    matches!(h, Handler::FriendCategories),
                    p,
                )
                .await;
            }
            let enriched = boolean(p, "with_profile", false)?;
            let snapshot = manager
                .roster(
                    record,
                    if enriched {
                        Kind::FriendsProfiles
                    } else {
                        Kind::Friends
                    },
                    true,
                    None,
                )
                .await
                .map_err(from_error)?;
            let Snapshot::Friends(friends) = &*snapshot else {
                unreachable!("friend roster requested")
            };
            friend_rows(friends, matches!(h, Handler::FriendCategories))
        }
        Handler::Members | Handler::MemberInfo => {
            let refresh = boolean(p, "no_cache", false)?;
            let group = id(p, "group_id")? as u32;
            let user = if matches!(h, Handler::MemberInfo) {
                Some(id(p, "user_id")? as u32)
            } else {
                None
            };
            let snapshot = manager
                .roster(record, Kind::Members(group), refresh, user)
                .await;
            if let (Err(e), Some(user)) = (&snapshot, user)
                && !refresh
                && e.code == "ACCOUNT_OFFLINE"
            {
                return observed_contact(root, "member", group, user).await;
            }
            let snapshot = snapshot.map_err(from_error)?;
            let Snapshot::Members {
                members,
                robot_ranges,
            } = &*snapshot
            else {
                unreachable!("member roster requested")
            };
            if let Some(user) = user {
                let m = members
                    .iter()
                    .find(|m| m.user_id == user)
                    .ok_or_else(|| failed(100, "MEMBER_NOT_IN_ROSTER"))?;
                let row = member_row(group, m, robot_ranges);
                let row = profile::with_member_profile(row, group, user, || async {
                    let snapshot = manager
                        .roster(record, Kind::Profile(user), refresh, Some(user))
                        .await
                        .map_err(from_error)?;
                    let Snapshot::Detail(profile) = &*snapshot else {
                        unreachable!()
                    };
                    Ok(profile.clone())
                })
                .await?;
                profile::with_member_card(row, group, user, || async {
                    let account = manager.account(Some(record.id)).await.map_err(from_error)?;
                    let request =
                        core::contacts::member_card_request(group, user).map_err(from_error)?;
                    let response = account
                        .request(core::contacts::MEMBER_CARD.into(), request)
                        .await
                        .map_err(request_error)?;
                    core::contacts::member_card_response(&response.body, user)
                        .map_err(operations::business_error)
                })
                .await
                .map(profile::member_defaults)
            } else {
                Ok(member_list(group, members, robot_ranges))
            }
        }
        Handler::ObservedUser => {
            let refresh = boolean(p, "no_cache", false)?;
            let user = id(p, "user_id")? as u32;
            let (profile, queried_remote) = match manager
                .roster(record, Kind::Profile(user), refresh, Some(user))
                .await
            {
                Ok(snapshot) => {
                    let Snapshot::Detail(v) = &*snapshot else {
                        unreachable!()
                    };
                    (v.clone(), true)
                }
                Err(e) if !refresh && e.code == "ACCOUNT_OFFLINE" => {
                    (observed_contact(root, "user", 0, user).await?, false)
                }
                Err(e) => return Err(from_error(e)),
            };
            profile::with_login_days(profile, user, || async {
                if !queried_remote {
                    return Ok(None);
                }
                let account = manager.account(Some(record.id)).await.map_err(from_error)?;
                if account.status().await.online {
                    let request = core::contacts::login_days_request(user).map_err(from_error)?;
                    let response = account
                        .request(core::contacts::LOGIN_DAYS.into(), request)
                        .await
                        .map_err(request_error)?;
                    return core::contacts::login_days_response(&response.body, user)
                        .map(Some)
                        .map_err(operations::business_error);
                }
                Ok(None)
            })
            .await
        }
        Handler::QuickReply => quick::execute(app, record, p).await,
        Handler::GroupHistory | Handler::FriendHistory => {
            if matches!(h, Handler::GroupHistory) {
                return history::group(app, record, p).await;
            }
            history::private(app, record, p).await
        }
        Handler::GroupSend | Handler::PrivateSend | Handler::Send => {
            progress::checkpoint(json!({"delivery":"not-sent","read_stage":"send_prepare"}));
            let private = private_route(h, p)?;
            let group = id(p, if private { "user_id" } else { "group_id" })?;
            let temporary = if private && p.get("group_id").is_some_and(|v| v != "" && v != 0) {
                Some(id(p, "group_id")? as u32)
            } else {
                None
            };
            let mut parts = segments(p)?;
            if let Some(nodes) = forward_nodes(&parts)? {
                if p.get("messages")
                    .is_some_and(|other| other != &json!(nodes))
                {
                    return Err(bad());
                }
                let mut params = p.clone();
                params.as_object_mut().ok_or_else(bad)?.remove("message");
                params["messages"] = nodes.into();
                return Box::pin(forward::execute(
                    app,
                    record,
                    if private {
                        "send_private_forward_msg"
                    } else {
                        "send_group_forward_msg"
                    },
                    &params,
                ))
                .await;
            }
            if private {
                normalize_private_mentions(&mut parts)?;
            }
            if parts.iter().any(|p| p["type"] == "file") {
                if temporary.is_some() {
                    return Err(failed(100, "FILE_SEGMENT_COMBINATION"));
                }
                if parts.len() > 1 {
                    return file_upload::send_mixed(
                        app,
                        record,
                        if private { None } else { Some(group as u32) },
                        group as u32,
                        parts,
                    )
                    .await;
                }
                return file_upload::send_segment(
                    app,
                    record,
                    if private { None } else { Some(group as u32) },
                    group as u32,
                    &parts[0],
                )
                .await;
            }
            if private
                && parts.iter().any(|p| {
                    !matches!(
                        p["type"].as_str(),
                        Some(
                            "text"
                                | "face"
                                | "forward"
                                | "image"
                                | "record"
                                | "video"
                                | "reply"
                                | "json"
                                | "music"
                                | "xml"
                        )
                    )
                })
            {
                return Err(failed(100, "PRIVATE_SEGMENT_UNSUPPORTED"));
            }
            media::validate_parts(&parts)?;
            let ordinary: Vec<_> = parts
                .iter()
                .filter(|p| {
                    !matches!(
                        p["type"].as_str(),
                        Some("image" | "record" | "video" | "music")
                    )
                })
                .cloned()
                .collect();
            outgoing(&root, group, &ordinary, private)?;
            let outgoing = progress::before_send(media::prepare(
                app,
                record,
                if private { None } else { Some(group as u32) },
                group as u32,
                &mut parts,
                temporary,
            ))
            .await
            .map_err(|mut error| {
                if let Some(state) = error.get("delivery").cloned() {
                    error["upload_delivery"] = state;
                }
                error["delivery"] = "not-sent".into();
                error
            })?;
            let target = if let Some(g) = temporary {
                core::message::Target::Temporary {
                    group_uin: g,
                    uid: operations::group_uid(app, record, group as u32, g.into()).await?,
                    uin: group as u32,
                }
            } else if private {
                core::message::Target::Private {
                    uid: String::new(),
                    uin: Some(group as u32),
                }
            } else {
                core::message::Target::Group {
                    group_uin: group.to_string(),
                }
            };
            core::message::encode_message(&target, &outgoing, 1, 1).map_err(|_| bad())?;
            let account = manager.account(Some(record.id)).await.map_err(from_error)?;
            let request_id = Uuid::new_v4().to_string();
            progress::checkpoint(json!({}));
            let receipt = account
                .send_segments(target, outgoing, request_id.clone())
                .await
                .map_err(|e| {
                    let mut r = failed(100, e.code);
                    r["delivery"] = json!(e.delivery);
                    r
                })?;
            if receipt.delivery != "server-accepted" {
                let mut r = failed(100, receipt.reason);
                r["delivery"] = receipt.delivery.into();
                return Err(r);
            }
            // `message_sent` carries the same sender shape as an incoming
            // message event. The local account is the sender, so its nickname
            // comes from the authenticated profile and a group membership gives
            // the card and role.
            let mut sender = local_sender(&account, self_id as u32).await;
            let identity = if private {
                None
            } else {
                member_identity(manager, record, group as u32, self_id as u32).await
            };
            if let Some(identity) = identity {
                if !identity.nickname.is_empty() {
                    sender["nickname"] = identity.nickname.into();
                }
                sender["card"] = identity.card.into();
                sender["role"] = identity.role.into();
                if let Some((is_owner, is_admin)) = core::contacts::role_flags(identity.role) {
                    sender["is_owner"] = is_owner.into();
                    sender["is_admin"] = is_admin.into();
                }
            } else if !private {
                sender["card"] = String::new().into();
            }
            let mut event = json!({"post_type":"message_sent","message_type":if private {"private"} else {"group"},"sub_type":if private {"friend"} else {"normal"},"self_id":self_id,"user_id":self_id,"sender":sender,"group_id":group,"time":receipt.time_seconds,"message_seq":receipt.message_sequence.as_deref().and_then(|v|v.parse::<u32>().ok()),"font":0,"message":parts,"raw_message":raw_output(&parts)});
            event["client_sequence"] = json!(receipt.client_sequence);
            event["message_random"] = json!(receipt.random);
            if private {
                event.as_object_mut().unwrap().remove("group_id");
                event["target_id"] = group.into();
                event["nt_sequence"] = event["message_seq"].clone();
                if let Some(g) = temporary {
                    event["sub_type"] = "group".into();
                    event["group_id"] = g.into();
                }
            }
            let saved = messages::insert(&root, &request_id, event, group)
                .map_err(|e| {
                    let mut v = from_error(e);
                    v["delivery"] = "server-accepted".into();
                    v
                })?
                .ok_or_else(|| {
                    let mut error = failed(100, "MESSAGE_INDEX_CONFLICT");
                    error["delivery"] = "server-accepted".into();
                    error
                })?;
            Ok(json!({"message_id":saved["message_id"],"delivery":"server-accepted"}))
        }
        Handler::TestStream => {
            if boolean(p, "error", false)? {
                Err(failed(100, "This is a test error"))
            } else {
                Ok(
                    json!({"type":"response","data_type":"data_complete","data":"Stream transmission complete"}),
                )
            }
        }
        Handler::Upload => {
            app.uploads
                .clone()
                .chunk_async(record.id, root, p.clone())
                .await
        }
        Handler::Clean => app.uploads.clone().clean_async(record.id).await,
        Handler::CleanCache => {
            app.uploads.clone().clean_async(record.id).await?;
            Ok(Value::Null)
        }
        Handler::Download => Err(failed(100, "UPLOAD_NOT_FOUND")),
        Handler::Unsupported => Err(failed(100, doc["reason"].as_str().unwrap())),
    }
}
pub(super) fn stream_action(r: &Value) -> bool {
    r["action"]
        .as_str()
        .and_then(|s| REGISTRY.names.get(s))
        .is_some_and(|i| REGISTRY.docs[*i]["stream"] == true)
}
pub(super) fn frames(app: Arc<App>, record: Record, request: Value) -> BoxStream<'static, Value> {
    async_stream::stream! {
        use base64::Engine;
        let started = Instant::now();
        let request_id = tong_runtime::logging::request_id();
        let name = request["action"].as_str().unwrap_or("");
        let empty = json!({});
        let params = request.get("params").unwrap_or(&empty);
        let doc = REGISTRY.names.get(name).map(|i| &REGISTRY.docs[*i]);
        let stream = doc.is_some_and(|d| d["stream"] == true);
        let decorate = |mut response: Value| {
            if let Some(echo) = request.get("echo") { response["echo"] = echo.clone(); }
            if stream { response["stream"] = "stream-action".into(); }
            response
        };
        let mut result = if name.is_empty() || !params.is_object() {
            failed(1400, "INVALID_REQUEST")
        } else if let Some(doc) = doc {
            let handler = Handler::for_name(doc["name"].as_str().unwrap());
            if matches!(handler, Handler::TestStream) && boolean(params, "error", false).is_ok() {
                for index in 1..=10 {
                    yield decorate(ok(json!({"type":"stream","data_type":"data_chunk","data":format!("Index-> {index}")})));
                    tokio::task::yield_now().await;
                }
            }
            if matches!(handler, Handler::Download) {
                let size = number(params, "chunk_size", Some(65536)).and_then(|n| if (1..=262144).contains(&n) {Ok(n as usize)} else {Err(bad())});
                let opened = match size { Ok(_) => resources::Reader::open(&app, &record, doc["name"].as_str().unwrap(), params).await, Err(e) => Err(e) };
                match opened {
                    Err(failure) => failure,
                    Ok(mut reader) => {
                        let size = number(params, "chunk_size", Some(65536)).unwrap() as usize;
                        yield decorate(ok(json!({"type":"stream","data_type":"file_info",
                            "file_name":reader.name,"file_size":reader.size.unwrap_or(0),"file_size_known":reader.size.is_some(),"chunk_size":size})));
                        let mut index=0usize;
                        let failure=loop {
                            match reader.read(size).await {
                                Ok(Some(chunk)) => {
                                    let encoded=base64::engine::general_purpose::STANDARD.encode(&chunk);
                                    let progress=reader.size.filter(|n| *n>0).map_or(0, |n| (reader.received*100).div_ceil(n));
                                    yield decorate(ok(json!({"type":"stream","data_type":"file_chunk","index":index,
                                        "size":chunk.len(),"base64_size":encoded.len(),"data":encoded,"progress":progress})));
                                    index+=1;
                                }
                                Ok(None)=>break None,
                                Err(e)=>break Some(e),
                            }
                        };
                        match failure {Some(e)=>e, None=>ok(json!({"type":"response","data_type":"file_complete","file_name":reader.name,
                            "total_chunks":index,"total_bytes":reader.received,"message":"Download completed"}))}
                    }
                }
            } else {
                match progress::run(Duration::from_secs(ACTION_TIMEOUT_SECONDS),tong_runtime::logging::REQUEST_ID.scope(request_id.clone(), execute(&app, &record, handler, doc, params))).await {
                    Ok(data) if doc["name"] == "set_restart" => json!({"status":"async","retcode":1,"data":data}),
                    Ok(data) => ok(data),
                    Err(failure) => failure,
                }
            }
        } else {
            failed(1404, "UNKNOWN_ACTION")
        };
        // Keep the requested name for unsupported capability probes. Restrict
        // it to an action identifier so arbitrary input cannot leak into logs.
        let canonical = doc.map_or_else(|| diagnostic_action(name), |d| d["name"].as_str().unwrap());
        let cookie_domain = if matches!(Handler::for_name(canonical), Handler::Web) {
            web::cookie_domain(canonical, params).ok()
        } else { None };
        if result["status"] == "failed" {
            if let Some(domain) = cookie_domain { result["domain"] = domain.into(); }
            if result["message"] == "WEB_DOMAIN_DENIED" { result["remoteCode"] = 1003.into(); }
            if result.get("delivery").is_none()
                && matches!(Handler::for_name(canonical), Handler::GroupSend | Handler::PrivateSend | Handler::Send | Handler::QuickReply | Handler::Packet | Handler::SsoAction | Handler::GroupAdmin | Handler::GroupFile | Handler::GroupRequest | Handler::MessageAction | Handler::Forward | Handler::Queries | Handler::Web | Handler::Qzone | Handler::QzonePublic | Handler::GroupWeb | Handler::QzoneFeeds | Handler::Album | Handler::Misc | Handler::Flash | Handler::ProfileLike | Handler::Extra | Handler::Resource | Handler::FileUpload | Handler::Owner | Handler::CustomFace | Handler::Collection | Handler::FriendDress | Handler::FlashDownload | Handler::FlashUpload | Handler::AlbumUpload | Handler::Interactions | Handler::Legacy) {
                result["delivery"] = "not-sent".into();
            }
            if stream {
                result["data"] = json!({"type":"error","message":result["message"]});
            }
        }
        app.events.scoped(&record.id.to_string()).publish_activity_lazy(&record.uin, || {
        // Omit arbitrary params and echo from activity. Both may contain credentials.
        let mut public_params = json!({});
        for field in ["message_id", "user_id", "group_id", "count"] {
            if let Some(id) = integer(&params[field]) { public_params[field] = id.into(); }
        }
        if let Some(domain) = cookie_domain { public_params["domain"] = domain.into(); }
        let mut public_result = result.clone();
        if let Some(fields)=public_result.as_object_mut() {
            for key in ["completed_results","completed_reactions","uploaded_resources","uploaded_resource_stages","next_cursor","resolution_cursor","res_id","forward_id","file_id"] {
                if fields.contains_key(key) { fields.insert(key.into(),json!({"redacted":true})); }
            }
        }
        redact_media(&mut public_result);
        if canonical == "send_packet" {
            public_result["data"] = if let Some(body) = result["data"].as_str() {
                json!({"redacted":true,"bytes":body.len()/2})
            } else { Value::Null };
        }
        if matches!(canonical,"get_group_file_url"|"get_private_file_url"|"get_rkey"|"get_rkey_server") {public_result["data"]=json!({"redacted":true});}
        if matches!(Handler::for_name(canonical),Handler::Resource|Handler::Download|Handler::Upload) {public_result["data"]=json!({"redacted":true});}
        if matches!(Handler::for_name(canonical),Handler::Extra|Handler::FileUpload|Handler::Owner|Handler::CustomFace|Handler::Collection|Handler::FriendDress|Handler::FlashDownload|Handler::FlashUpload|Handler::AlbumUpload|Handler::Interactions | Handler::Legacy) {public_result["data"]=json!({"redacted":true});}
        if matches!(Handler::for_name(canonical),Handler::Web|Handler::Qzone|Handler::QzonePublic|Handler::GroupWeb|Handler::QzoneFeeds|Handler::Album|Handler::Misc|Handler::Flash|Handler::ProfileLike) {public_result["data"]=json!({"redacted":true});}
        json!({"kind":"action","uin":record.uin,"action":canonical,"params":public_params,
            "response":public_result,"ms":started.elapsed().as_millis()})
        });
        app.events.scoped(&record.id.to_string()).publish("onebot", json!({"uin":record.uin,"accountName":record.label,
            "action":canonical,"requestId":request_id,"durationMs":started.elapsed().as_millis() as u64,
            "domain":cookie_domain,"remoteCode":result["remoteCode"],
            "readOnly":doc.is_some_and(|d| d["readOnly"] == true),
            "outcome":if result["status"] == "failed" {"failed"} else {"ok"},
            "code":if result["status"] == "failed" {result["message"].as_str().unwrap_or("ONEBOT_FAILED")} else {"ONEBOT_OK"}}));
        yield decorate(result);
    }.boxed()
}
pub(super) async fn last(app: Arc<App>, record: Record, request: Value) -> Value {
    let mut frames = frames(app, record, request);
    let mut result = Value::Null;
    while let Some(v) = frames.next().await {
        result = v
    }
    result
}

fn diagnostic_action(name: &str) -> &str {
    if !name.is_empty()
        && name.len() <= 128
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
    {
        name
    } else {
        "(invalid action)"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unsupported_actions_keep_their_name_without_logging_arbitrary_input() {
        assert_eq!(
            diagnostic_action("get_guild_service_profile"),
            "get_guild_service_profile"
        );
        for name in [
            "",
            "secret\nnext-line",
            "https://host?token=secret",
            &"a".repeat(129),
        ] {
            assert_eq!(diagnostic_action(name), "(invalid action)");
        }
    }
    #[test]
    fn raw_packet_preflight_checks_hex_lifecycle_and_rsp_before_connecting() {
        assert_eq!(
            packet_parameters(&json!({"cmd":"Synthetic.Query","data":"AB01","rsp":false})).unwrap(),
            ("Synthetic.Query", vec![171, 1], false)
        );
        for params in [
            json!({"cmd":"bad cmd"}),
            json!({"cmd":"Synthetic.Query","data":"1"}),
            json!({"cmd":"Synthetic.Query","rsp":1}),
        ] {
            assert_eq!(packet_parameters(&params).unwrap_err()["retcode"], 1400);
        }
        for cmd in [
            core::sso::REGISTER,
            core::sso::ACK,
            "wtlogin.login",
            "trpc.o3.test",
        ] {
            assert_eq!(
                packet_parameters(&json!({"cmd":cmd})).unwrap_err()["wording"],
                "SSO_LIFECYCLE_COMMAND"
            );
        }
    }
    #[test]
    fn group_detail_uses_real_fields_without_overwriting_fresh_values() {
        let base = json!({"group_id":42,"group_name":"old","member_count":10,"max_member_count":100,"group_description":"known"});
        let out = merge_group_detail(
            &json!({"group_id":42,"group_name":"new","member_count":11}),
            Some(base),
        )
        .unwrap();
        assert_eq!(out["member_count"], 11);
        assert_eq!(out["group_description"], "known");
        assert_eq!(
            merge_group_detail(&json!({"group_id":42}), None).unwrap_err()["wording"],
            "GROUP_DETAIL_FIELDS_UNAVAILABLE"
        );
    }

    #[test]
    fn send_routing_rejects_invalid_or_conflicting_explicit_types() {
        for input in [
            json!({"message_type":null}),
            json!({"message_type":1}),
            json!({"message_type":"other"}),
        ] {
            assert!(private_route(Handler::Send, &input).is_err());
        }
        assert!(private_route(Handler::GroupSend, &json!({"message_type":"private"})).is_err());
        assert!(private_route(Handler::PrivateSend, &json!({"message_type":"group"})).is_err());
        assert!(
            private_route(
                Handler::Send,
                &json!({"message_type":"private","group_id":9,"user_id":8})
            )
            .unwrap()
        );
        assert!(!private_route(Handler::Send, &json!({"group_id":9,"user_id":8})).unwrap());
        assert!(private_route(Handler::Send, &json!({"user_id":8})).unwrap());
    }

    fn action(name: &str) -> &'static Value {
        REGISTRY
            .docs
            .iter()
            .find(|doc| doc["name"] == name)
            .expect("catalog action")
    }

    #[test]
    fn aliases_resolve_to_the_same_canonical_action_contract() {
        for canonical in [
            "fetch_ptt_text",
            "send_packet",
            ".handle_quick_operation",
            "get_rkey",
            "ocr_image",
        ] {
            let doc = action(canonical);
            let index = REGISTRY.names.get(canonical).unwrap();
            for alias in doc["aliases"].as_array().unwrap() {
                let alias = alias.as_str().unwrap();
                assert_eq!(REGISTRY.names.get(alias), Some(index), "{alias}");
                assert_eq!(
                    REGISTRY.docs[*REGISTRY.names.get(alias).unwrap()]["name"],
                    canonical
                );
            }
        }
        let correct = action("upload_forward_msg");
        let legacy_index = REGISTRY.names.get("upload_foward_msg").unwrap();
        let legacy = &REGISTRY.docs[*legacy_index];
        assert_eq!(
            *legacy_index,
            *REGISTRY.names.get("upload_forward_msg").unwrap()
        );
        assert!(
            correct["aliases"]
                .as_array()
                .unwrap()
                .iter()
                .any(|alias| alias == "upload_foward_msg")
        );
        assert!(matches!(
            Handler::for_name("upload_forward_msg"),
            Handler::Forward
        ));
        assert!(matches!(
            Handler::for_name("upload_foward_msg"),
            Handler::Forward
        ));
        assert_eq!(correct["params"], legacy["params"]);
        assert_eq!(correct["returnsSchema"], legacy["returnsSchema"]);
        assert_eq!(correct["coverage"], legacy["coverage"]);
        assert_eq!(correct["reason"], legacy["reason"]);
    }

    #[test]
    fn formerly_placeholder_actions_publish_their_implemented_parameters() {
        let params = |name: &str| {
            action(name)["params"]
                .as_array()
                .unwrap()
                .iter()
                .map(|param| param["name"].as_str().unwrap())
                .collect::<Vec<_>>()
        };
        assert_eq!(params("set_group_anonymous"), ["group_id", "enable"]);
        assert_eq!(
            params("set_group_anonymous_ban"),
            [
                "group_id",
                "duration",
                "anonymous",
                "anonymous_flag",
                "flag"
            ]
        );
        assert_eq!(
            params("get_recent_contact"),
            ["count", "no_cache", "local_only", "with_metadata"]
        );
        assert_eq!(params("_set_model_show"), ["model", "model_show"]);
        for name in [
            "set_group_anonymous",
            "set_group_anonymous_ban",
            "get_recent_contact",
            "_set_model_show",
        ] {
            let summary = action(name)["summary"].as_str().unwrap();
            assert!(!summary.contains("占位"), "{name}: {summary}");
            assert!(!summary.contains("未实现"), "{name}: {summary}");
        }
    }

    #[test]
    fn input_schema_matches_effective_parameters_for_every_action() {
        for doc in &REGISTRY.docs {
            let name = doc["name"].as_str().unwrap();
            let params = doc["params"].as_array().unwrap();
            let property_names = doc["inputSchema"]["properties"]
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect::<std::collections::HashSet<_>>();
            let param_names = params
                .iter()
                .map(|param| param["name"].as_str().unwrap())
                .collect::<std::collections::HashSet<_>>();
            assert_eq!(property_names, param_names, "{name}");

            let required = params
                .iter()
                .filter(|param| param["required"] == true)
                .map(|param| param["name"].as_str().unwrap())
                .collect::<Vec<_>>();
            let schema_required = doc["inputSchema"]["required"]
                .as_array()
                .map(|items| {
                    items
                        .iter()
                        .map(|item| item.as_str().unwrap())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            assert_eq!(schema_required, required, "{name}");
        }
    }

    #[test]
    fn recent_contact_catalog_describes_sync_and_local_index_results() {
        let doc = action("get_recent_contact");
        assert!(
            doc["returns"]
                .as_str()
                .unwrap()
                .contains("sync_unsupported_entries")
        );
        assert!(!doc["returns"].as_str().unwrap().contains("占位"));
        assert!(!doc["summary"].as_str().unwrap().contains("占位"));
        assert_eq!(doc["inputSchema"]["properties"]["count"]["maximum"], 1000);
        assert_eq!(
            doc["inputSchema"]["properties"]["no_cache"]["default"],
            false
        );
        assert_eq!(
            doc["inputSchema"]["properties"]["local_only"]["default"],
            false
        );
        assert_eq!(
            doc["inputSchema"]["properties"]["with_metadata"]["default"],
            false
        );
        let variants = &doc["returnsSchema"]["oneOf"];
        assert_eq!(variants[0]["type"], "array");
        assert_eq!(
            variants[0]["items"]["properties"]["syncUnsupportedEntries"]["type"],
            "integer"
        );
        assert_eq!(variants[1]["properties"]["contacts"], variants[0]);
        assert_eq!(
            variants[1]["properties"]["sync_unsupported_entries"]["type"],
            json!(["integer", "null"])
        );
        assert!(
            doc["examples"]
                .as_array()
                .unwrap()
                .iter()
                .all(|example| !example["summary"].as_str().unwrap().contains("占位"))
        );
    }

    #[test]
    fn request_catalog_exposes_round_trip_cursor_contracts() {
        let schema = &action("get_group_system_msg")["returnsSchema"]["oneOf"][0];
        let cursor = &schema["items"]["properties"]["next_cursor"];
        assert_eq!(cursor["type"], "object");
        assert_eq!(cursor["required"], json!(["normal", "filtered"]));
        for name in [
            "get_group_system_msg",
            "get_group_ignored_notifies",
            "get_group_ignore_add_request",
        ] {
            assert!(
                action(name)["params"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|p| p["name"] == "cursor")
            );
            assert_eq!(
                action(name)["returnsSchema"]["oneOf"][0]["items"]["properties"]["next_cursor"]["type"],
                "object"
            );
            assert_eq!(
                action(name)["returnsSchema"]["oneOf"][0]["items"]["properties"]["request_id"]["type"],
                json!(["integer", "string"])
            );
        }
    }
}

#[cfg(test)]
mod standard_tests;

#[cfg(test)]
mod group_compat_tests;
