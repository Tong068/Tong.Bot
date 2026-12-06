CREATE INDEX IF NOT EXISTS messages_latest_order ON messages(
    kind,peer,timestamp DESC,
    CASE kind WHEN 'group' THEN json_extract(event,'$.message_seq') ELSE json_extract(event,'$.nt_sequence') END DESC,id DESC
);
CREATE TABLE IF NOT EXISTS latest_messages(
    kind TEXT NOT NULL,peer INTEGER NOT NULL,id INTEGER NOT NULL,timestamp INTEGER NOT NULL,
    PRIMARY KEY(kind,peer)
);
CREATE INDEX IF NOT EXISTS latest_messages_time ON latest_messages(timestamp DESC,id DESC);
INSERT OR REPLACE INTO latest_messages(kind,peer,id,timestamp)
SELECT kind,peer,id,timestamp FROM (
    SELECT kind,peer,id,timestamp,ROW_NUMBER() OVER(PARTITION BY kind,peer ORDER BY timestamp DESC,
        CASE kind WHEN 'group' THEN json_extract(event,'$.message_seq') ELSE json_extract(event,'$.nt_sequence') END DESC,id DESC) AS position
    FROM messages
) WHERE position=1;
CREATE TRIGGER IF NOT EXISTS latest_message_insert AFTER INSERT ON messages BEGIN
    INSERT OR REPLACE INTO latest_messages(kind,peer,id,timestamp)
    SELECT kind,peer,id,timestamp FROM messages WHERE kind=NEW.kind AND peer=NEW.peer
    ORDER BY timestamp DESC,CASE kind WHEN 'group' THEN json_extract(event,'$.message_seq') ELSE json_extract(event,'$.nt_sequence') END DESC,id DESC LIMIT 1;
END;
CREATE TRIGGER IF NOT EXISTS latest_message_update AFTER UPDATE ON messages BEGIN
    DELETE FROM latest_messages WHERE kind=OLD.kind AND peer=OLD.peer;
    INSERT OR REPLACE INTO latest_messages(kind,peer,id,timestamp)
    SELECT kind,peer,id,timestamp FROM messages WHERE kind=OLD.kind AND peer=OLD.peer
    ORDER BY timestamp DESC,CASE kind WHEN 'group' THEN json_extract(event,'$.message_seq') ELSE json_extract(event,'$.nt_sequence') END DESC,id DESC LIMIT 1;
    INSERT OR REPLACE INTO latest_messages(kind,peer,id,timestamp)
    SELECT kind,peer,id,timestamp FROM messages WHERE kind=NEW.kind AND peer=NEW.peer
    ORDER BY timestamp DESC,CASE kind WHEN 'group' THEN json_extract(event,'$.message_seq') ELSE json_extract(event,'$.nt_sequence') END DESC,id DESC LIMIT 1;
END;
CREATE TRIGGER IF NOT EXISTS latest_message_delete AFTER DELETE ON messages BEGIN
    DELETE FROM latest_messages WHERE kind=OLD.kind AND peer=OLD.peer;
    INSERT OR REPLACE INTO latest_messages(kind,peer,id,timestamp)
    SELECT kind,peer,id,timestamp FROM messages WHERE kind=OLD.kind AND peer=OLD.peer
    ORDER BY timestamp DESC,CASE kind WHEN 'group' THEN json_extract(event,'$.message_seq') ELSE json_extract(event,'$.nt_sequence') END DESC,id DESC LIMIT 1;
END;
