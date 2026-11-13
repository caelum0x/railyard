-- Repository forge-scoped uniqueness (Rithub master plan §5.4, follow-up to
-- 20261113000000_forge_connections). Goal: a GitHub `owner/name` and a Gitea
-- `owner/name` must be able to coexist as two distinct Repository rows.
--
-- Today both `Repository.fullName` (global @unique) and the compound
-- `(owner, name)` unique index are GLOBAL, so inserting a Gitea repo whose
-- owner/name happens to match an existing GitHub repo would fail with a
-- unique-constraint violation on either index. This migration rescopes both
-- constraints to include `forge`.
--
-- Non-destructive: no columns are dropped and no rows are touched. Every
-- existing row already has `forge = 'github'` (the column default added in
-- 20261113000000), so the old globally-unique data trivially satisfies the
-- new forge-scoped constraints -- there is nothing to deduplicate.

DROP INDEX IF EXISTS "Repository_fullName_key";
DROP INDEX IF EXISTS "Repository_owner_name_key";

CREATE UNIQUE INDEX "Repository_forge_fullName_key" ON "Repository"("forge", "fullName");
CREATE UNIQUE INDEX "Repository_forge_owner_name_key" ON "Repository"("forge", "owner", "name");
