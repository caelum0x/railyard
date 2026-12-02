/**
 * Send a signed forge webhook delivery exactly the way the forge would.
 *
 *   npx ts-node src/scripts/forgeWebhookSend.ts <rit-forge-key> push http://localhost:4000/api/v1/forge/webhooks/incoming <secret> [payload.json]
 *   npx ts-node src/scripts/forgeWebhookSend.ts github push http://localhost:4000/api/v1/github/webhooks/incoming <secret> [payload.json]
 *
 * <rit-forge-key> is RIT_FORGE (see ../forge/types.ts) — run with no args to see it in the usage error.
 * Without a payload file a realistic sample push payload is used. the engine bodies
 * are pretty-printed (json.MarshalIndent, 2 spaces) like real deliveries so the
 * raw-body HMAC path is exercised; GitHub bodies are compact.
 * Pass --tamper to corrupt the signature and prove the 401 path.
 */
import { readFileSync } from 'fs';
import { randomUUID } from 'crypto';
import { buildSignedHeaders } from '../forge/webhook/detect';
import { ForgeKind, isForgeKind, RIT_FORGE, RIT_FORGE_HEADER_PREFIX } from '../forge/types';

function samplePush(forge: ForgeKind): Record<string, unknown> {
  const sha = 'a1b2c3d4e5f60718293a4b5c6d7e8f9012345678';
  const before = '0000000000000000000000000000000000000001';
  if (forge === RIT_FORGE) {
    const repoUrl = 'https://git.ereboslab.com/caelum0x/toolgate';
    return {
      ref: 'refs/heads/main',
      before,
      after: sha,
      compare_url: `${repoUrl}/compare/${before}...${sha}`,
      commits: [
        {
          id: sha,
          message: 'feat: forge adapter smoke commit\n\nBody line',
          url: `${repoUrl}/commit/${sha}`,
          author: { name: 'caelum0x', email: 'caelum0x@noreply.git.ereboslab.com', username: 'caelum0x' },
          committer: { name: 'caelum0x', email: 'caelum0x@noreply.git.ereboslab.com', username: 'caelum0x' },
          verification: null,
          timestamp: new Date().toISOString(),
          added: ['src/forge/index.ts'],
          removed: [],
          modified: [],
        },
      ],
      total_commits: 1,
      head_commit: { id: sha, message: 'feat: forge adapter smoke commit', url: `${repoUrl}/commit/${sha}` },
      repository: {
        id: 25,
        owner: { id: 1, login: 'caelum0x', username: 'caelum0x', avatar_url: 'https://git.ereboslab.com/avatars/x', html_url: 'https://git.ereboslab.com/caelum0x' },
        name: 'toolgate',
        full_name: 'caelum0x/toolgate',
        description: 'Scribase Toolgate',
        private: false,
        fork: false,
        html_url: repoUrl,
        stars_count: 3,
        forks_count: 0,
        watchers_count: 1,
        open_issues_count: 0,
        default_branch: 'main',
      },
      pusher: { id: 1, login: 'caelum0x', username: 'caelum0x', avatar_url: 'https://git.ereboslab.com/avatars/x' },
      sender: { id: 1, login: 'caelum0x', username: 'caelum0x', avatar_url: 'https://git.ereboslab.com/avatars/x', html_url: 'https://git.ereboslab.com/caelum0x' },
    };
  }
  const repoUrl = 'https://github.com/legacy-gh-user/demo-repo';
  return {
    ref: 'refs/heads/main',
    before,
    after: sha,
    created: false,
    deleted: false,
    forced: false,
    compare: `${repoUrl}/compare/${before.slice(0, 12)}...${sha.slice(0, 12)}`,
    commits: [
      {
        id: sha,
        tree_id: sha,
        distinct: true,
        message: 'feat: github path still works\n\nBody',
        timestamp: new Date().toISOString(),
        url: `${repoUrl}/commit/${sha}`,
        author: { name: 'Legacy GH', email: 'legacy@example.test', username: 'legacy-gh-user' },
        committer: { name: 'GitHub', email: 'noreply@github.com', username: 'web-flow' },
        added: ['README.md'],
        removed: [],
        modified: [],
      },
    ],
    head_commit: { id: sha, message: 'feat: github path still works' },
    repository: {
      id: 123456,
      node_id: 'R_kgDO',
      name: 'demo-repo',
      full_name: 'legacy-gh-user/demo-repo',
      private: false,
      owner: { login: 'legacy-gh-user', id: 99001, avatar_url: 'https://avatars.githubusercontent.com/u/99001' },
      html_url: repoUrl,
      stargazers_count: 12,
      forks_count: 2,
      watchers_count: 12,
      default_branch: 'main',
      master_branch: 'main',
    },
    pusher: { name: 'legacy-gh-user', email: 'legacy@example.test' },
    sender: { login: 'legacy-gh-user', id: 99001, avatar_url: 'https://avatars.githubusercontent.com/u/99001', html_url: 'https://github.com/legacy-gh-user' },
  };
}

async function main(): Promise<void> {
  const args = process.argv.slice(2).filter((a) => !a.startsWith('--'));
  const tamper = process.argv.includes('--tamper');
  const [forgeArg, event = 'push', url, secret, payloadPath] = args;
  if (!isForgeKind(forgeArg) || !url || !secret) {
    throw new Error(`usage: forgeWebhookSend.ts <github|${RIT_FORGE}> <event> <url> <secret> [payload.json] [--tamper]`);
  }
  const forge: ForgeKind = forgeArg;
  const payload = payloadPath ? (JSON.parse(readFileSync(payloadPath, 'utf8')) as Record<string, unknown>) : samplePush(forge);
  // the engine: json.MarshalIndent(p, "", "  ") ; GitHub: compact JSON
  const body = Buffer.from(forge === RIT_FORGE ? JSON.stringify(payload, null, 2) : JSON.stringify(payload), 'utf8');
  const deliveryId = randomUUID();
  const headers = buildSignedHeaders(forge, event, deliveryId, body, tamper ? `${secret}-tampered` : secret);

  const response = await fetch(url, { method: 'POST', headers, body });
  const text = await response.text();
  process.stdout.write(
    JSON.stringify(
      {
        forge,
        event,
        deliveryId,
        sentHeaders: Object.keys(headers),
        signatureHeader: forge === RIT_FORGE ? headers[`${RIT_FORGE_HEADER_PREFIX}Signature`] : headers['X-Hub-Signature-256'],
        bodyBytes: body.length,
        prettyPrinted: forge === RIT_FORGE,
        status: response.status,
        response: text.slice(0, 300),
      },
      null,
      1
    ) + '\n'
  );
  if (!response.ok && !tamper) process.exit(2);
}

main().catch((error: unknown) => {
  process.stderr.write(`forgeWebhookSend failed: ${error instanceof Error ? error.message : String(error)}\n`);
  process.exit(1);
});
