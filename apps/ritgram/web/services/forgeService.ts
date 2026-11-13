import api from './api'

// ---------------------------------------------------------------------------
// Types (mirror backend ForgeConnectionInfo — see
// apps/ritgram/backend/src/services/forgeConnectionService.ts)
// ---------------------------------------------------------------------------

export type ForgeKind = 'github' | 'gitea'

export interface ForgeConnection {
  forge: ForgeKind
  login: string | null
  forgeUserId: string | null
  baseUrl: string | null
  avatarUrl: string | null
  profileUrl: string | null
  tokenType: string
  connectedAt: string
  updatedAt: string
}

export interface ForgeAvailability {
  forge: ForgeKind
  baseUrl: string
  connected: boolean
}

export interface ForgeListResult {
  connections: ForgeConnection[]
  available: ForgeAvailability[]
}

export interface GiteaProfile {
  id: string
  login: string
  avatarUrl?: string
  htmlUrl?: string
}

export const forgeService = {
  /** All of the current user's forge connections (GitHub + Gitea/Rithub). */
  list: async (): Promise<ForgeListResult> => {
    const { data } = await api.get('/forges')
    return data.data
  },

  /**
   * Connect a Rithub (Gitea) account with a personal access token. The server
   * verifies the token against the instance's `/api/v1/user` before storing it.
   */
  connectGitea: async (
    token: string,
    baseUrl?: string,
  ): Promise<{ connection: ForgeConnection; profile: GiteaProfile }> => {
    const { data } = await api.post('/forges/gitea/connect', {
      token,
      ...(baseUrl ? { baseUrl } : {}),
    })
    return data.data
  },

  /** Disconnect a forge (GitHub or Rithub/Gitea) for the current user. */
  disconnect: async (forge: ForgeKind): Promise<void> => {
    await api.delete(`/forges/${forge}`)
  },
}
