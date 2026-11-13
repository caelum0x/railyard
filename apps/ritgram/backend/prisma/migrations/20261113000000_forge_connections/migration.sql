-- Forge abstraction (Rithub master plan §5.4): per-user forge connections +
-- forge tags on repositories, webhooks and activity rows.

-- AlterTable: Repository
ALTER TABLE "Repository" ADD COLUMN "forge" TEXT NOT NULL DEFAULT 'github';
ALTER TABLE "Repository" ADD COLUMN "forgeRepoId" TEXT;
CREATE INDEX "Repository_forge_idx" ON "Repository"("forge");

-- AlterTable: GitHubWebhook
ALTER TABLE "GitHubWebhook" ADD COLUMN "forge" TEXT NOT NULL DEFAULT 'github';

-- AlterTable: RepositoryActivity
ALTER TABLE "RepositoryActivity" ADD COLUMN "forge" TEXT NOT NULL DEFAULT 'github';
CREATE INDEX "RepositoryActivity_forge_idx" ON "RepositoryActivity"("forge");

-- CreateTable: ForgeConnection
CREATE TABLE "ForgeConnection" (
    "id" TEXT NOT NULL,
    "userId" TEXT NOT NULL,
    "forge" TEXT NOT NULL,
    "forgeUserId" TEXT,
    "login" TEXT,
    "accessToken" TEXT NOT NULL,
    "tokenType" TEXT NOT NULL DEFAULT 'oauth',
    "scopes" TEXT[] DEFAULT ARRAY[]::TEXT[],
    "baseUrl" TEXT,
    "avatarUrl" TEXT,
    "profileUrl" TEXT,
    "lastSyncedAt" TIMESTAMP(3),
    "createdAt" TIMESTAMP(3) NOT NULL DEFAULT CURRENT_TIMESTAMP,
    "updatedAt" TIMESTAMP(3) NOT NULL,

    CONSTRAINT "ForgeConnection_pkey" PRIMARY KEY ("id")
);

CREATE UNIQUE INDEX "ForgeConnection_userId_forge_key" ON "ForgeConnection"("userId", "forge");
CREATE INDEX "ForgeConnection_forge_forgeUserId_idx" ON "ForgeConnection"("forge", "forgeUserId");
CREATE INDEX "ForgeConnection_forge_login_idx" ON "ForgeConnection"("forge", "login");

ALTER TABLE "ForgeConnection" ADD CONSTRAINT "ForgeConnection_userId_fkey"
    FOREIGN KEY ("userId") REFERENCES "User"("id") ON DELETE CASCADE ON UPDATE CASCADE;

-- Backfill: every user with a stored GitHub token gets a github connection.
-- User.githubAccessToken is intentionally kept (read fallback for old code paths).
INSERT INTO "ForgeConnection" ("id", "userId", "forge", "forgeUserId", "login", "accessToken", "tokenType", "profileUrl", "createdAt", "updatedAt")
SELECT
    'fc_' || replace(gen_random_uuid()::text, '-', ''),
    u."id",
    'github',
    u."githubId",
    u."githubUsername",
    u."githubAccessToken",
    'oauth',
    CASE WHEN u."githubUsername" IS NOT NULL THEN 'https://github.com/' || u."githubUsername" ELSE NULL END,
    CURRENT_TIMESTAMP,
    CURRENT_TIMESTAMP
FROM "User" u
WHERE u."githubAccessToken" IS NOT NULL
ON CONFLICT ("userId", "forge") DO NOTHING;
