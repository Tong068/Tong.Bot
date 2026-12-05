use super::*;
use operations::{business_error, oidb_form, string};
use tong_runtime::core::{
    codec::{self, bytes, uint},
    message_actions::{nested, rows, scalar, success, text},
};
fn nonempty<'a>(p: &'a Value, key: &str, default: Option<&'a str>) -> Result<&'a str, Value> {
    let s = string(p, key, default)?;
    if s.is_empty() {
        return Err(bad());
    }
    Ok(s)
}
pub(super) async fn execute(app: &App, r: &Record, name: &str, p: &Value) -> Result<Value, Value> {
    let g = id(p, "group_id")? as u32;
    if matches!(name, "get_group_root_files" | "get_group_files_by_folder") {
        let mut folder = "/";
        if name == "get_group_files_by_folder" {
            folder = string(p, "folder_id", Some(""))?;
            let alias = string(p, "folder", Some(""))?;
            if folder.is_empty() {
                folder = if alias.is_empty() { "/" } else { alias };
            }
        }
        return list(app, r, g, folder).await;
    }
    if name == "get_group_file_system_info" {
        let count = oidb_form(
            app,
            r,
            (0x6d8, 2),
            bytes(3, [uint(1, g.into()), uint(2, 7), uint(3, 102)].concat()),
            true,
            true,
        )
        .await?;
        let space = oidb_form(
            app,
            r,
            (0x6d8, 3),
            bytes(4, [uint(1, g.into()), uint(2, 7)].concat()),
            true,
            true,
        )
        .await?;
        let parse = || -> core::Result<_> {
            let count = nested(&count, 3)?;
            let space = nested(&space, 4)?;
            success(&count, 1)?;
            success(&space, 1)?;
            let limit = codec::scalar(&count, 6)?.ok_or(Error {
                code: "FILE_COUNT_MISSING",
            })?;
            let total = codec::scalar(&space, 4)?.ok_or(Error {
                code: "FILE_SPACE_MISSING",
            })?;
            Ok(
                json!({"file_count":scalar(&count,4)?,"limit_count":limit,"used_space":scalar(&space,5)?,"total_space":total}),
            )
        };
        return parse().map_err(business_error);
    }
    let (service, method, tag, body) = match name {
        "get_group_file_url" => (
            0x6d6,
            2,
            3,
            [
                uint(1, g.into()),
                uint(2, 7),
                uint(3, group_admin::word(p, "busid", Some(102))?),
                bytes(4, nonempty(p, "file_id", None)?),
            ]
            .concat(),
        ),
        "delete_group_file" => (
            0x6d6,
            3,
            4,
            [
                uint(1, g.into()),
                uint(3, 102),
                bytes(5, nonempty(p, "file_id", None)?),
            ]
            .concat(),
        ),
        "move_group_file" => (
            0x6d6,
            5,
            6,
            [
                uint(1, g.into()),
                uint(2, 7),
                uint(3, 102),
                bytes(4, nonempty(p, "file_id", None)?),
                bytes(5, nonempty(p, "parent_directory", None)?),
                bytes(6, nonempty(p, "target_directory", None)?),
            ]
            .concat(),
        ),
        "rename_group_file" => {
            let parent = string(p, "current_parent_directory", Some("/"))?;
            (
                0x6d6,
                4,
                5,
                [
                    uint(1, g.into()),
                    uint(3, 102),
                    bytes(4, nonempty(p, "file_id", None)?),
                    bytes(5, if parent.is_empty() { "/" } else { parent }),
                    bytes(6, nonempty(p, "new_name", None)?),
                ]
                .concat(),
            )
        }
        "create_group_file_folder" => (
            0x6d7,
            0,
            1,
            [
                uint(1, g.into()),
                bytes(3, nonempty(p, "parent_id", Some("/"))?),
                bytes(4, nonempty(p, "name", None)?),
            ]
            .concat(),
        ),
        "delete_group_file_folder" | "delete_group_folder" => (
            0x6d7,
            1,
            2,
            [uint(1, g.into()), bytes(3, nonempty(p, "folder_id", None)?)].concat(),
        ),
        "rename_group_file_folder" => {
            let name = string(p, "new_folder_name", Some(""))?;
            let alias = string(p, "name", Some(""))?;
            let name = if name.is_empty() { alias } else { name };
            if name.is_empty() {
                return Err(bad());
            }
            (
                0x6d7,
                2,
                3,
                [
                    uint(1, g.into()),
                    bytes(3, nonempty(p, "folder_id", None)?),
                    bytes(4, name),
                ]
                .concat(),
            )
        }
        _ => return Err(failed(100, "ACTION_BACKEND_UNAVAILABLE")),
    };
    let f = oidb_form(app, r, (service, method), bytes(tag, body), true, true).await?;
    let parse = || -> core::Result<Value> {
        let f = nested(&f, tag)?;
        success(&f, 1)?;
        if name == "get_group_file_url" {
            let dns = text(&f, 5)?;
            let dns = if dns.is_empty() { text(&f, 4)? } else { dns };
            let key = codec::blob(&f, 6)?.filter(|b| !b.is_empty()).ok_or(Error {
                code: "FILE_URL_MISSING",
            })?;
            core::check(
                !dns.is_empty()
                    && dns
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b".-:".contains(&b)),
                "FILE_URL_INVALID",
            )?;
            let mut url = reqwest::Url::parse(&format!(
                "https://{dns}/ftn_handler/{}/",
                hex::encode_upper(key)
            ))
            .map_err(|_| Error {
                code: "FILE_URL_INVALID",
            })?;
            url.query_pairs_mut()
                .append_pair("fname", p["file_id"].as_str().unwrap());
            return Ok(json!({"url":url.as_str()}));
        }
        if name == "rename_group_file" {
            return Ok(json!({"ok":true}));
        }
        if name == "create_group_file_folder" {
            let f = nested(&f, 4)?;
            let id = text(&f, 1)?;
            core::check(!id.is_empty(), "FOLDER_ID_MISSING")?;
            return Ok(
                json!({"result":{"retCode":0,"retMsg":"success"},"groupItem":{"folderInfo":{"folderId":id,"folderName":text(&f,3)?,"folderPath":text(&f,2)?,"createTime":scalar(&f,4)?,"modifyTime":scalar(&f,5)?,"createUin":scalar(&f,6)?,"modifyUin":scalar(&f,9)?}}}),
            );
        }
        Ok(Value::Null)
    };
    parse().map_err(business_error)
}
async fn list(app: &App, r: &Record, g: u32, folder: &str) -> Result<Value, Value> {
    let mut files = Vec::new();
    let mut folders = Vec::new();
    let mut start = 0;
    let mut seen = std::collections::HashSet::new();
    let account = app
        .manager
        .as_ref()
        .unwrap()
        .account(Some(r.id))
        .await
        .map_err(from_error)?;
    let generation = account.status().await.generation;
    for _ in 0..100 {
        if account.status().await.generation != generation {
            return Err(failed(100, "FILE_CONNECTION_CHANGED"));
        }
        let f = oidb_form(
            app,
            r,
            (0x6d8, 1),
            bytes(
                2,
                [
                    uint(1, g.into()),
                    uint(2, 7),
                    bytes(3, folder),
                    uint(5, 100),
                    uint(9, 1),
                    uint(13, start),
                    uint(17, 2),
                    uint(18, 0),
                ]
                .concat(),
            ),
            true,
            true,
        )
        .await?;
        if codec::blob(&f, 2).map_err(business_error)?.is_none() {
            return Ok(json!({"files":files,"folders":folders}));
        }
        let parse = || -> core::Result<_> {
            let f = nested(&f, 2)?;
            success(&f, 1)?;
            Ok((rows(&f, 5)?, scalar(&f, 4)? != 0))
        };
        let (items, end) = parse().map_err(business_error)?;
        if items.len() > 100 {
            return Err(failed(100, "FILE_PAGE_LIMIT"));
        }
        start += items.len() as u64;
        if items.is_empty() && !end {
            return Err(failed(100, "FILE_CURSOR_STALLED"));
        }
        for item in items {
            let parse = || -> core::Result<(bool, String, Value)> {
                match scalar(&item, 1)? {
                    1 => {
                        let f = nested(&item, 3)?;
                        let id = text(&f, 1)?;
                        Ok((
                            true,
                            id.clone(),
                            json!({"group_id":g,"file_id":id,"file_name":text(&f,2)?,"file_size":scalar(&f,3)?,"busid":scalar(&f,4)?,"upload_time":scalar(&f,6)?,"dead_time":scalar(&f,7)?,"modify_time":scalar(&f,8)?,"download_times":scalar(&f,9)?,"uploader":scalar(&f,15)?,"uploader_name":text(&f,14)?}),
                        ))
                    }
                    2 => {
                        let f = nested(&item, 2)?;
                        let id = text(&f, 1)?;
                        Ok((
                            false,
                            id.clone(),
                            json!({"group_id":g,"folder_id":id,"folder_name":text(&f,3)?,"create_time":scalar(&f,4)?,"creator":scalar(&f,6)?,"create_name":text(&f,7)?,"total_file_count":scalar(&f,8)?,"last_upload_time":scalar(&f,5)?,"last_uploader":scalar(&f,9)?,"last_uploader_name":text(&f,10)?}),
                        ))
                    }
                    _ => Err(Error {
                        code: "FILE_ITEM_UNSUPPORTED",
                    }),
                }
            };
            let (file, id, value) = parse().map_err(business_error)?;
            if id.is_empty() || !seen.insert((file, id)) {
                return Err(failed(100, "FILE_DUPLICATE_ID"));
            }
            if file {
                files.push(value);
            } else {
                folders.push(value);
            }
        }
        if end {
            return Ok(json!({"files":files,"folders":folders}));
        }
    }
    Err(failed(100, "FILE_PAGE_LIMIT"))
}
