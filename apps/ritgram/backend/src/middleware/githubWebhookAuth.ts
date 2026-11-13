/**
 * Kept for import compatibility. The verifier now lives in forgeWebhookAuth.ts
 * and accepts both GitHub and Gitea deliveries.
 */
export {
  WebhookRequest,
  verifyForgeWebhook,
  verifyGitHubWebhook,
  generateWebhookSecret,
} from './forgeWebhookAuth';
