-- Migration 0003: the acceptance of a rootful container runtime (docs/specs/WB-012-tasks.md 3.4,
-- docs/p0/07 section 3.2, docs/p0/08 section 6.4).
--
-- Two columns on `execution_node`: when an installation administrator accepted the rootful runtime
-- of the node, and who. Both set or both empty. Every existing row has neither, so it stays valid.
-- A re-enrollment clears both (`update_node_reenrolled`). The dispatcher reads the row by its
-- primary key, so no index. No grant changes: `wb_app` already holds UPDATE on the table.

-- A blocked ALTER would queue behind long readers and stop every later one of the table.
SET LOCAL lock_timeout = '10s';

-- The foreign key takes a lock on `app_user` after the ALTER has locked `execution_node`; the server
-- locks them the other way round (`app_user`, then `execution_node`, see `nodes.rs`). Taking
-- `app_user` first, in the order of the server, leaves no cycle. SHARE ROW EXCLUSIVE: the mode that
-- the foreign key needs, and it lets plain reads go on.
LOCK TABLE app_user IN SHARE ROW EXCLUSIVE MODE;

ALTER TABLE execution_node
    ADD COLUMN rootful_accepted_at timestamptz,
    ADD COLUMN rootful_accepted_by uuid REFERENCES app_user (id),
    ADD CONSTRAINT execution_node_rootful_accepted_both
        CHECK ((rootful_accepted_at IS NULL) = (rootful_accepted_by IS NULL));
