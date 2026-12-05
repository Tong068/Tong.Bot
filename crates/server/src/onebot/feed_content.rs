//! Nonexecuting HTML extraction scoped to one feed; comments and video covers are excluded.
use super::*;
use scraper::{ElementRef, Html, Selector};
fn class(e: ElementRef<'_>, name: &str) -> bool {
    e.value().classes().any(|c| c == name)
}
fn belongs(e: ElementRef<'_>, root: ElementRef<'_>) -> bool {
    for ancestor in e.ancestors().filter_map(ElementRef::wrap) {
        if ancestor.id() == root.id() {
            return true;
        }
        if [
            "mod-comments",
            "comments-list",
            "f-item-passive",
            "f-ct-video",
        ]
        .iter()
        .any(|c| class(ancestor, c))
        {
            return false;
        }
    }
    false
}
fn text(e: ElementRef<'_>, out: &mut String, depth: usize) {
    if depth > 128 {
        return;
    }
    for child in e.children() {
        match child.value() {
            scraper::Node::Text(v) => {
                let mut whitespace = false;
                for c in v.chars() {
                    if c.is_whitespace() {
                        if !whitespace {
                            out.push(' ');
                        }
                        whitespace = true;
                    } else {
                        out.push(c);
                        whitespace = false;
                    }
                }
            }
            scraper::Node::Element(_) => {
                let child = ElementRef::wrap(child).unwrap();
                let name = child.value().name();
                if child.attr("data-cmd") == Some("qz_toggle")
                    || class(child, "load_img")
                    || matches!(name, "script" | "style" | "iframe" | "object")
                {
                    continue;
                }
                if name == "br" {
                    out.push('\n');
                } else if name == "img" {
                    out.push_str(child.attr("alt").unwrap_or(""));
                } else {
                    let block = matches!(name, "div" | "p" | "li");
                    if block {
                        out.push('\n');
                    }
                    text(child, out, depth + 1);
                    if block {
                        out.push('\n');
                    }
                }
            }
            _ => {}
        }
    }
}
fn content(e: ElementRef<'_>) -> String {
    let mut s = String::new();
    text(e, &mut s, 0);
    let lines = s.lines().map(str::trim).collect::<Vec<_>>().join("\n");
    let mut result = String::new();
    let mut newlines = 0;
    for c in lines.chars() {
        if c == '\n' {
            newlines += 1;
            if newlines > 2 {
                continue;
            }
        } else {
            newlines = 0;
        }
        result.push(c);
    }
    result.trim().into()
}
fn url(s: &str) -> Option<String> {
    let u = reqwest::Url::parse(&if s.starts_with("//") {
        format!("https:{s}")
    } else {
        s.into()
    })
    .ok()?;
    matches!(u.scheme(), "https" | "http").then(|| u.to_string())
}
pub(super) fn extract(row: &mut Value) -> Result<(), Value> {
    let html = row["html"].as_str().ok_or_else(bad)?;
    if html.len() > 2 * 1024 * 1024 {
        return Err(failed(100, "QZONE_HTML_LIMIT"));
    }
    let doc = Html::parse_fragment(html);
    let all = Selector::parse("*").unwrap();
    if doc.select(&all).take(32769).count() > 32768 {
        return Err(failed(100, "QZONE_HTML_LIMIT"));
    }
    let key = row["key"].as_str().unwrap_or("");
    let owner = row["uin"].to_string();
    let Some(body) = doc
        .select(&all)
        .find(|e| class(*e, "f-item") && e.attr("data-key") == Some(key))
    else {
        return Ok(());
    };
    let elements = body
        .select(&all)
        .filter(|e| belongs(*e, body))
        .collect::<Vec<_>>();
    if row["appid"] == 311
        && let Some(meta) = elements.iter().find(|e| {
            e.attr("name") == Some("feed_data")
                && e.attr("data-uin") == Some(owner.as_str())
                && e.attr("data-fkey") == Some(key)
        })
        && let Some(tid) = meta.attr("data-tid")
    {
        row["tid"] = tid.into();
    }
    let nodes = elements
        .iter()
        .copied()
        .filter(|e| class(*e, "f-info"))
        .collect::<Vec<_>>();
    let complete = nodes
        .iter()
        .copied()
        .find(|e| class(*e, "qz_info_complete") && !content(*e).is_empty());
    if let Some(node) = complete.or_else(|| {
        nodes
            .iter()
            .copied()
            .find(|e| !class(*e, "qz_info_complete"))
    }) {
        row["content"] = content(node).into();
        row["content_complete"] = (complete.is_some()
            || !node
                .select(&all)
                .any(|e| e.attr("data-cmd") == Some("qz_toggle")))
        .into();
    }
    let mut images = Vec::new();
    for item in elements.iter().copied().filter(|e| {
        class(*e, "img-item")
            && e.attr("data-v_itemid").is_none()
            && e.attr("data-videotype").is_none()
    }) {
        if let Some(full) = item
            .attr("data-originurl")
            .or_else(|| item.attr("data-url3"))
            .and_then(url)
        {
            if !images.contains(&full) {
                images.push(full);
            }
            continue;
        }
        for image in item.select(&all).filter(|e| e.value().name() == "img") {
            if let Some(src) = image
                .attr("truesrc")
                .or_else(|| image.attr("src"))
                .and_then(url)
                && !images.contains(&src)
            {
                images.push(src);
            }
        }
    }
    row["images"] = json!(images);
    if row["like_count"].is_null() {
        let root = body
            .ancestors()
            .filter_map(ElementRef::wrap)
            .find(|e| class(*e, "f-single"))
            .unwrap_or(body);
        if let Some(n) = root
            .select(&all)
            .find(|e| class(*e, "qz_like_btn_v3") && belongs(*e, root))
            .and_then(|e| e.attr("data-likecnt"))
            .and_then(|s| s.parse::<u64>().ok())
            .filter(|n| *n <= 9007199254740991)
        {
            row["like_count"] = n.into();
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scoped_html_excludes_comments_scripts_and_video_covers() {
        let mut row = json!({"key":"post","uin":42,"appid":311,"html":r#"<div class="f-single"><div class="f-item" data-key="post"><i name="feed_data" data-uin="42" data-fkey="post" data-tid="tid"></i><div class="f-info">partial<a data-cmd="qz_toggle">more</a></div><div class="f-info qz_info_complete">A &amp; B<br><img alt="笑"><script>bad()</script></div><div class="img-item" data-originurl="//img.qq.com/full"><img src="https://img.qq.com/thumb"></div><div class="f-ct-video"><div class="img-item"><img src="https://img.qq.com/video"></div></div><div class="mod-comments"><div class="f-info">comment</div><i class="qz_like_btn_v3" data-likecnt="99"></i></div></div><i class="qz_like_btn_v3" data-likecnt="7"></i></div>"#});
        extract(&mut row).unwrap();
        assert_eq!(row["content"], "A & B\n笑");
        assert_eq!(row["tid"], "tid");
        assert_eq!(row["images"], json!(["https://img.qq.com/full"]));
        assert_eq!(row["like_count"], 7);
        assert_eq!(row["content_complete"], true);
        row["key"] = "wrong".into();
        row.as_object_mut().unwrap().remove("content");
        extract(&mut row).unwrap();
        assert!(row.get("content").is_none());
    }
}
