import axios from 'axios';
import prisma from '../utils/prisma';
import logger from '../utils/logger';
import { upsertForgeConnection } from './forgeConnectionService';
import jwt from 'jsonwebtoken';
import { config } from '../config/env';

interface GitHubUser {
  id: number;
  login: string;
  email: string | null;
  avatar_url: string;
  name: string | null;
}

interface GoogleUser {
  id: string;
  email: string;
  verified_email: boolean;
  name: string;
  picture: string;
}

interface AuthResult {
  user: {
    id: string;
    email: string;
    username: string | null;
    avatar: string | null;
    githubUsername?: string | null;
  };
  account: any;
  accessToken: string;
  refreshToken: string;
  isNewUser: boolean;
}

/**
 * Exchange GitHub authorization code for access token
 */
export const getGitHubAccessToken = async (code: string): Promise<string> => {
  const clientId = process.env.GITHUB_CLIENT_ID;
  const clientSecret = process.env.GITHUB_CLIENT_SECRET;

  if (!clientId || !clientSecret) {
    throw new Error('GitHub OAuth not configured');
  }

  const response = await axios.post(
    'https://github.com/login/oauth/access_token',
    {
      client_id: clientId,
      client_secret: clientSecret,
      code,
    },
    {
      headers: {
        Accept: 'application/json',
      },
    }
  );

  if (response.data.error) {
    logger.error('GitHub OAuth error:', response.data);
    throw new Error(response.data.error_description || 'GitHub authentication failed');
  }

  return response.data.access_token;
};

/**
 * Get GitHub user info using access token
 */
export const getGitHubUser = async (accessToken: string): Promise<GitHubUser> => {
  const response = await axios.get('https://api.github.com/user', {
    headers: {
      Authorization: `Bearer ${accessToken}`,
    },
  });

  // Get primary email if not public
  if (!response.data.email) {
    const emailsResponse = await axios.get('https://api.github.com/user/emails', {
      headers: {
        Authorization: `Bearer ${accessToken}`,
      },
    });

    const primaryEmail = emailsResponse.data.find(
      (e: { primary: boolean; verified: boolean }) => e.primary && e.verified
    );

    if (primaryEmail) {
      response.data.email = primaryEmail.email;
    }
  }

  return response.data;
};

/**
 * Authenticate with GitHub OAuth
 */
export const authenticateWithGitHub = async (code: string): Promise<AuthResult> => {
  const githubAccessToken = await getGitHubAccessToken(code);
  const githubUser = await getGitHubUser(githubAccessToken);

  if (!githubUser.email) {
    throw new Error('Email not available from GitHub. Please make your email public or add a verified email.');
  }

  // Check if user exists with this GitHub ID
  let user = await prisma.user.findUnique({
    where: { githubId: githubUser.id.toString() },
  });

  let isNewUser = false;

  if (!user) {
    // Check if user exists with this email
    user = await prisma.user.findUnique({
      where: { email: githubUser.email },
    });

    if (user) {
      // Link GitHub to existing account
      user = await prisma.user.update({
        where: { id: user.id },
        data: {
          githubId: githubUser.id.toString(),
          githubUsername: githubUser.login,
          githubAccessToken: githubAccessToken,
          avatar: user.avatar || githubUser.avatar_url,
        },
      });
    } else {
      // Create new user
      isNewUser = true;
      user = await prisma.user.create({
        data: {
          email: githubUser.email,
          githubId: githubUser.id.toString(),
          githubUsername: githubUser.login,
          githubAccessToken: githubAccessToken,
          username: githubUser.login,
          displayName: githubUser.name || githubUser.login,
          avatar: githubUser.avatar_url,
          emailVerified: true, // GitHub emails are verified
        },
      });

      // Create account
      await prisma.account.create({
        data: {
          type: 'USER',
          username: githubUser.login,
          displayName: githubUser.name || githubUser.login,
          avatar: githubUser.avatar_url,
          userId: user.id,
        },
      });
    }
  } else {
    // Update GitHub access token
    user = await prisma.user.update({
      where: { id: user.id },
      data: {
        githubAccessToken: githubAccessToken,
        githubUsername: githubUser.login,
      },
    });
  }

  // Dual-write the credential into the per-forge connection table so forge-aware
  // code paths (Rithub/Gitea alongside GitHub) see this user. Legacy columns stay.
  await upsertForgeConnection({
    userId: user.id,
    forge: 'github',
    accessToken: githubAccessToken,
    forgeUserId: githubUser.id.toString(),
    login: githubUser.login,
    tokenType: 'oauth',
    avatarUrl: githubUser.avatar_url ?? null,
    profileUrl: `https://github.com/${githubUser.login}`,
  }).catch((error: unknown) => {
    logger.error('GitHub OAuth: failed to upsert forge connection', error);
  });

  // Get or create account
  let account = await prisma.account.findFirst({
    where: { userId: user.id },
  });

  if (!account) {
    account = await prisma.account.create({
      data: {
        type: 'USER',
        username: user.username || githubUser.login,
        displayName: user.displayName || githubUser.name || githubUser.login,
        avatar: user.avatar,
        userId: user.id,
      },
    });
  }

  // Generate tokens
  const accessToken = jwt.sign(
    { userId: user.id },
    config.jwt.secret,
    { expiresIn: config.jwt.expiresIn as jwt.SignOptions['expiresIn'] }
  );

  const refreshToken = jwt.sign(
    { userId: user.id },
    config.jwt.secret,
    { expiresIn: config.jwt.refreshExpiresIn as jwt.SignOptions['expiresIn'] }
  );

  // Create session
  await prisma.session.create({
    data: {
      userId: user.id,
      refreshToken,
      expiresAt: new Date(Date.now() + 30 * 24 * 60 * 60 * 1000),
    },
  });

  logger.info(`GitHub auth successful for user ${user.id} (${isNewUser ? 'new' : 'existing'})`);

  return {
    user: {
      id: user.id,
      email: user.email,
      username: user.username,
      avatar: user.avatar,
      githubUsername: user.githubUsername,
    },
    account,
    accessToken,
    refreshToken,
    isNewUser,
  };
};

/**
 * Exchange Google authorization code for tokens
 */
export const getGoogleTokens = async (code: string): Promise<{ accessToken: string; idToken: string }> => {
  const clientId = process.env.GOOGLE_CLIENT_ID;
  const clientSecret = process.env.GOOGLE_CLIENT_SECRET;
  const redirectUri = process.env.GOOGLE_REDIRECT_URI || `${process.env.FRONTEND_URL}/auth/google/callback`;

  if (!clientId || !clientSecret) {
    throw new Error('Google OAuth not configured');
  }

  const response = await axios.post(
    'https://oauth2.googleapis.com/token',
    {
      code,
      client_id: clientId,
      client_secret: clientSecret,
      redirect_uri: redirectUri,
      grant_type: 'authorization_code',
    },
    {
      headers: {
        'Content-Type': 'application/x-www-form-urlencoded',
      },
    }
  );

  if (response.data.error) {
    logger.error('Google OAuth error:', response.data);
    throw new Error(response.data.error_description || 'Google authentication failed');
  }

  return {
    accessToken: response.data.access_token,
    idToken: response.data.id_token,
  };
};

/**
 * Get Google user info
 */
export const getGoogleUser = async (accessToken: string): Promise<GoogleUser> => {
  const response = await axios.get('https://www.googleapis.com/oauth2/v2/userinfo', {
    headers: {
      Authorization: `Bearer ${accessToken}`,
    },
  });

  return response.data;
};

/**
 * Authenticate with Google OAuth
 */
export const authenticateWithGoogle = async (code: string): Promise<AuthResult> => {
  const { accessToken: googleAccessToken } = await getGoogleTokens(code);
  const googleUser = await getGoogleUser(googleAccessToken);

  if (!googleUser.verified_email) {
    throw new Error('Email not verified with Google');
  }

  // Check if user exists with this Google ID
  let user = await prisma.user.findUnique({
    where: { googleId: googleUser.id },
  });

  let isNewUser = false;

  if (!user) {
    // Check if user exists with this email
    user = await prisma.user.findUnique({
      where: { email: googleUser.email },
    });

    if (user) {
      // Link Google to existing account
      user = await prisma.user.update({
        where: { id: user.id },
        data: {
          googleId: googleUser.id,
          avatar: user.avatar || googleUser.picture,
        },
      });
    } else {
      // Create new user
      isNewUser = true;
      const username = googleUser.email.split('@')[0].replace(/[^a-zA-Z0-9_]/g, '_');

      user = await prisma.user.create({
        data: {
          email: googleUser.email,
          googleId: googleUser.id,
          username,
          displayName: googleUser.name,
          avatar: googleUser.picture,
          emailVerified: true,
        },
      });

      // Create account
      await prisma.account.create({
        data: {
          type: 'USER',
          username,
          displayName: googleUser.name,
          avatar: googleUser.picture,
          userId: user.id,
        },
      });
    }
  }

  // Get or create account
  let account = await prisma.account.findFirst({
    where: { userId: user.id },
  });

  if (!account) {
    account = await prisma.account.create({
      data: {
        type: 'USER',
        username: user.username || googleUser.email.split('@')[0],
        displayName: user.displayName || googleUser.name,
        avatar: user.avatar,
        userId: user.id,
      },
    });
  }

  // Generate tokens
  const accessToken = jwt.sign(
    { userId: user.id },
    config.jwt.secret,
    { expiresIn: config.jwt.expiresIn as jwt.SignOptions['expiresIn'] }
  );

  const refreshToken = jwt.sign(
    { userId: user.id },
    config.jwt.secret,
    { expiresIn: config.jwt.refreshExpiresIn as jwt.SignOptions['expiresIn'] }
  );

  // Create session
  await prisma.session.create({
    data: {
      userId: user.id,
      refreshToken,
      expiresAt: new Date(Date.now() + 30 * 24 * 60 * 60 * 1000),
    },
  });

  logger.info(`Google auth successful for user ${user.id} (${isNewUser ? 'new' : 'existing'})`);

  return {
    user: {
      id: user.id,
      email: user.email,
      username: user.username,
      avatar: user.avatar,
    },
    account,
    accessToken,
    refreshToken,
    isNewUser,
  };
};

// ---------------------------------------------------------------------------
// Rithub (Gitea) OAuth2 — "Sign in with Rithub" (added 2026-11-17)
//
// Gitea has no dedicated `User.giteaId` column (unlike GitHub/Google), so
// identity is resolved through the existing per-forge `ForgeConnection` table
// (forge: 'gitea', forgeUserId), the same table the PAT-based "connect Gitea"
// flow already writes to (see forgeController.connectGitea). An OAuth2 sign-in
// and a PAT connect therefore converge on the same user once either exists.
//
// Gitea's own REST API (`/api/v1/user`) requires `Authorization: Bearer
// <token>` for OAuth2 access tokens (PATs use `Authorization: token <token>`,
// which is what GiteaForgeAdapter sends elsewhere — not reused here on purpose).
// ---------------------------------------------------------------------------

interface GiteaUser {
  id: number;
  login: string;
  email: string | null;
  avatar_url: string;
  full_name: string | null;
}

function giteaBaseUrl(): string {
  return (process.env.GITEA_BASE_URL || 'https://rithub.dev').replace(/\/+$/, '');
}

/** Exchange a Gitea OAuth2 authorization code for an access token. */
export const getGiteaAccessToken = async (code: string): Promise<string> => {
  const clientId = process.env.GITEA_OAUTH_CLIENT_ID;
  const clientSecret = process.env.GITEA_OAUTH_CLIENT_SECRET;
  const redirectUri = process.env.GITEA_OAUTH_REDIRECT_URI;

  if (!clientId || !clientSecret || !redirectUri) {
    throw new Error('Rithub OAuth not configured');
  }

  const response = await axios.post(
    `${giteaBaseUrl()}/login/oauth/access_token`,
    {
      client_id: clientId,
      client_secret: clientSecret,
      code,
      grant_type: 'authorization_code',
      redirect_uri: redirectUri,
    },
    { headers: { Accept: 'application/json', 'Content-Type': 'application/json' } }
  );

  if (response.data.error) {
    logger.error('Rithub OAuth error:', response.data);
    throw new Error(response.data.error_description || 'Rithub authentication failed');
  }

  return response.data.access_token;
};

/** Fetch the authenticated user's profile from Gitea using an OAuth2 bearer token. */
export const getGiteaUser = async (accessToken: string): Promise<GiteaUser> => {
  const response = await axios.get(`${giteaBaseUrl()}/api/v1/user`, {
    headers: { Authorization: `Bearer ${accessToken}` },
  });
  return response.data;
};

/** Authenticate (sign in or sign up) with Rithub (Gitea) OAuth2. */
export const authenticateWithGitea = async (code: string): Promise<AuthResult> => {
  const giteaAccessToken = await getGiteaAccessToken(code);
  const giteaUser = await getGiteaUser(giteaAccessToken);
  const giteaUserId = giteaUser.id.toString();

  // 1) Existing Rithub-linked user?
  let user = await prisma.user.findFirst({
    where: { forgeConnections: { some: { forge: 'gitea', forgeUserId: giteaUserId } } },
  });

  let isNewUser = false;

  if (!user && giteaUser.email) {
    // 2) Existing account with the same email — link Rithub to it.
    user = await prisma.user.findUnique({ where: { email: giteaUser.email } });
  }

  if (!user) {
    // 3) Brand new account from a Rithub identity.
    isNewUser = true;
    const email = giteaUser.email || `${giteaUser.login}@users.rithub.dev`;
    user = await prisma.user.create({
      data: {
        email,
        username: giteaUser.login,
        displayName: giteaUser.full_name || giteaUser.login,
        avatar: giteaUser.avatar_url,
        emailVerified: Boolean(giteaUser.email),
      },
    });

    await prisma.account.create({
      data: {
        type: 'USER',
        username: giteaUser.login,
        displayName: giteaUser.full_name || giteaUser.login,
        avatar: giteaUser.avatar_url,
        userId: user.id,
      },
    });
  }

  await upsertForgeConnection({
    userId: user.id,
    forge: 'gitea',
    accessToken: giteaAccessToken,
    forgeUserId: giteaUserId,
    login: giteaUser.login,
    tokenType: 'oauth',
    baseUrl: giteaBaseUrl(),
    avatarUrl: giteaUser.avatar_url ?? null,
    profileUrl: `${giteaBaseUrl()}/${giteaUser.login}`,
  }).catch((error: unknown) => {
    logger.error('Rithub OAuth: failed to upsert forge connection', error);
  });

  let account = await prisma.account.findFirst({ where: { userId: user.id } });
  if (!account) {
    account = await prisma.account.create({
      data: {
        type: 'USER',
        username: user.username || giteaUser.login,
        displayName: user.displayName || giteaUser.full_name || giteaUser.login,
        avatar: user.avatar,
        userId: user.id,
      },
    });
  }

  const accessToken = jwt.sign(
    { userId: user.id },
    config.jwt.secret,
    { expiresIn: config.jwt.expiresIn as jwt.SignOptions['expiresIn'] }
  );
  const refreshToken = jwt.sign(
    { userId: user.id },
    config.jwt.secret,
    { expiresIn: config.jwt.refreshExpiresIn as jwt.SignOptions['expiresIn'] }
  );

  await prisma.session.create({
    data: {
      userId: user.id,
      refreshToken,
      expiresAt: new Date(Date.now() + 30 * 24 * 60 * 60 * 1000),
    },
  });

  logger.info(`Rithub auth successful for user ${user.id} (${isNewUser ? 'new' : 'existing'})`);

  return {
    user: {
      id: user.id,
      email: user.email,
      username: user.username,
      avatar: user.avatar,
    },
    account,
    accessToken,
    refreshToken,
    isNewUser,
  };
};
