-- Migration 0002: break-glass (docs/specs/WB-009-tasks.md 2.7, ADR-0028).
--
-- The one exception to immutable data (08 section 12a): a role that owns the table, with
-- `wb.break_glass` set to `on`, replaces `platform_event.payload` or `audit_record.details` by a
-- tombstone, once. Also here: two indexes that the ingest of part D of WB-008 waits for, and
-- `wb_app` loses UPDATE and DELETE on `pki_ca`.

-- All table locks first, in the order in which every transaction of `serve` first locks these
-- tables: node row, stream, event, audit record. EXCLUSIVE, although the statements below need less:
-- `serve` starts with row locks (`FOR UPDATE`), and ingest writes an event before its stream, so a
-- weaker mode here ends in a deadlock. Reads go on and writers wait. The limit is per table, so
-- the wait for the four can add up to about 40 s.
SET LOCAL lock_timeout = '10s';
LOCK TABLE execution_node, event_stream, platform_event, audit_record IN EXCLUSIVE MODE;

CREATE FUNCTION wb_is_tombstone(v jsonb) RETURNS boolean
LANGUAGE sql IMMUTABLE SET search_path = pg_catalog, pg_temp AS $$
  SELECT CASE WHEN jsonb_typeof(v) = 'object' THEN
    coalesce(v - ARRAY['redacted_by_break_glass', 'at', 'reason'] = '{}'::jsonb
      AND v -> 'redacted_by_break_glass' = 'true'::jsonb
      AND jsonb_typeof(v -> 'at') = 'string'
      AND v ->> 'at' ~ '^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}\.[0-9]{6}Z$'
      AND v ->> 'reason' IN ('secret_leaked', 'secret_suspected'), false)
  ELSE false END
$$;

-- The argument is the one column that may change.
CREATE FUNCTION wb_redaction_only() RETURNS trigger
LANGUAGE plpgsql SET search_path = pg_catalog, pg_temp AS $$
DECLARE
  col text := TG_ARGV[0];
  o jsonb;
  n jsonb;
BEGIN
  IF TG_OP = 'UPDATE' THEN
    o := to_jsonb(OLD);
    n := to_jsonb(NEW);
    IF current_setting('wb.break_glass', true) = 'on'
       AND pg_has_role(current_user, (SELECT relowner FROM pg_catalog.pg_class WHERE oid = TG_RELID), 'USAGE')
       AND o - col = n - col
       AND NOT public.wb_is_tombstone(o -> col)
       AND public.wb_is_tombstone(n -> col)
       AND o ->> 'disposition' IS DISTINCT FROM 'quarantined'
       AND o ->> 'action' IS DISTINCT FROM 'data.break_glass' THEN
      RETURN NEW;
    END IF;
  END IF;
  RAISE EXCEPTION '% on % is not allowed: the table is append-only', TG_OP, TG_TABLE_NAME
    USING ERRCODE = '23001';
END
$$;

CREATE OR REPLACE TRIGGER platform_event_immutable BEFORE UPDATE OR DELETE ON platform_event
    FOR EACH ROW EXECUTE FUNCTION wb_redaction_only('payload');
CREATE OR REPLACE TRIGGER audit_record_immutable BEFORE UPDATE OR DELETE ON audit_record
    FOR EACH ROW EXECUTE FUNCTION wb_redaction_only('details');

CREATE INDEX event_stream_node_created_idx ON event_stream (node_id, created_at);
CREATE INDEX execution_node_last_boot_idx ON execution_node (last_boot_id);
REVOKE UPDATE, DELETE ON pki_ca FROM wb_app;

-- Closing check: any failure rolls the whole migration back.
DO $$
DECLARE
  found text;
BEGIN
  SELECT string_agg(t.name, ', ' ORDER BY t.name) INTO found
  FROM (VALUES
          ('platform_event', 'platform_event_immutable', 'wb_redaction_only'),
          ('audit_record', 'audit_record_immutable', 'wb_redaction_only'),
          ('platform_event', 'platform_event_no_truncate', 'wb_forbid_mutation'),
          ('audit_record', 'audit_record_no_truncate', 'wb_forbid_mutation'),
          ('execution_policy_snapshot', 'execution_policy_snapshot_immutable', 'wb_forbid_mutation'),
          ('execution_policy_snapshot', 'execution_policy_snapshot_no_truncate', 'wb_forbid_mutation')
       ) AS t(tbl, name, func)
  WHERE NOT EXISTS (
          SELECT 1 FROM pg_trigger g
          WHERE g.tgrelid = ('public.' || t.tbl)::regclass AND g.tgname = t.name
            AND g.tgenabled IN ('O', 'A')
            AND g.tgfoid = ('public.' || t.func || '()')::regprocedure);
  IF found IS NOT NULL THEN
    RAISE EXCEPTION 'trigger missing, disabled or calling another function: %', found;
  END IF;

  -- The owner test of `wb_redaction_only` rests on this.
  IF EXISTS (SELECT 1 FROM pg_auth_members WHERE member = 'wb_app'::regrole) THEN
    RAISE EXCEPTION 'wb_app is a member of a role (for example wb_owner or pg_write_all_data): remove the membership';
  END IF;

  -- `has_any_column_privilege` also sees a grant on the whole table.
  SELECT string_agg(t.name, ', ' ORDER BY t.name) INTO found
  FROM unnest(ARRAY['platform_event', 'audit_record', 'pki_ca']) AS t(name)
  WHERE has_any_column_privilege('wb_app', 'public.' || t.name, 'UPDATE')
     OR has_table_privilege('wb_app', 'public.' || t.name, 'DELETE');
  IF found IS NOT NULL THEN
    RAISE EXCEPTION 'wb_app has UPDATE or DELETE on: %', found;
  END IF;
END
$$;
