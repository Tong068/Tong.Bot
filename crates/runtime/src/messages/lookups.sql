-- 版本 3 仅索引身份和媒体，避免为了离线回退查询扫描历史并增加每条群消息的写入成本。
-- 兼容只有消息历史的旧库。UID 反查允许多个候选，不能强加唯一约束。
CREATE TABLE IF NOT EXISTS identities(uid TEXT PRIMARY KEY,uin INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS identities_uin ON identities(uin,uid);
CREATE TABLE IF NOT EXISTS media(
    id TEXT PRIMARY KEY,kind TEXT NOT NULL,name TEXT NOT NULL,md5 TEXT NOT NULL,resource TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS media_name_kind ON media(name,kind);
CREATE INDEX IF NOT EXISTS media_md5_kind ON media(md5 COLLATE NOCASE,kind);
