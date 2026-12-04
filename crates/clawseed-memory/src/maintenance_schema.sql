CREATE TABLE memory_maintenance_pending (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    user_id TEXT NOT NULL,
    memory_id TEXT NOT NULL UNIQUE
);
CREATE INDEX maintenance_user_seq ON memory_maintenance_pending(user_id, seq);
-- A bounded prefix keeps the index small even for long notes. Always compare full text.
CREATE INDEX maintenance_content ON memories(user_id, namespace, substr(content, 1, 64))
    WHERE category = 'core' AND superseded_by IS NULL;

INSERT INTO memory_maintenance_pending(user_id, memory_id)
SELECT user_id, id FROM memories WHERE category = 'core' AND superseded_by IS NULL;

CREATE TRIGGER maintenance_insert AFTER INSERT ON memories
WHEN NEW.category = 'core' AND NEW.superseded_by IS NULL BEGIN
    INSERT INTO memory_maintenance_pending(user_id, memory_id) VALUES (NEW.user_id, NEW.id);
END;

CREATE TRIGGER maintenance_update AFTER UPDATE ON memories
WHEN (OLD.user_id, OLD.namespace, OLD.key, OLD.content, OLD.category, OLD.session_id,
      OLD.importance, OLD.source_status, OLD.superseded_by)
  IS NOT (NEW.user_id, NEW.namespace, NEW.key, NEW.content, NEW.category, NEW.session_id,
          NEW.importance, NEW.source_status, NEW.superseded_by) BEGIN
    DELETE FROM memory_maintenance_pending WHERE memory_id = OLD.id;
    INSERT INTO memory_maintenance_pending(user_id, memory_id)
    SELECT NEW.user_id, NEW.id WHERE NEW.category = 'core' AND NEW.superseded_by IS NULL;
END;

CREATE TRIGGER maintenance_delete AFTER DELETE ON memories BEGIN
    DELETE FROM memory_maintenance_pending WHERE memory_id = OLD.id;
END;
