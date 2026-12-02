import api from './api'
import { RIT_FORGE } from '../lib/forge'

// ---------------------------------------------------------------------------
// Types (mirror backend ForgeConnectionInfo — see
// apps/ritgram/backend/src/services/forgeConnectionService.ts)
// ---------------------------------------------------------------------------

export type ForgeKind = 'github' | typeof RIT_FORGE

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

export interface RitProfile {
  id: string
  login: string
  avatarUrl?: string
  htmlUrl?: string
}

// Mirrors backend ForgeRepo (apps/ritgram/backend/src/forge/types.ts).
export interface ForgeRepo {
  forge: ForgeKind
  id: string
  owner: string
  name: string
  fullName: string
  description: string | null
  stars: number
  forks: number
  language: string | null
  htmlUrl: string
  isPrivate: boolean
}

export const forgeService = {
  /** All of the current user's forge connections (GitHub + Rithub). */
  list: async (): Promise<ForgeListResult> => {
    const { data } = await api.get('/forges')
    return data.data
  },

  /**
   * Connect a Rithub account with a personal access token. The server
   * verifies the token against the instance's `/api/v1/user` before storing it.
   */
  connectRit: async (
    token: string,
    baseUrl?: string,
  ): Promise<{ connection: ForgeConnection; profile: RitProfile }> => {
    const { data } = await api.post('/forges/rit/connect', {
      token,
      ...(baseUrl ? { baseUrl } : {}),
    })
    return data.data
  },

  /** Disconnect a forge (GitHub or Rithub) for the current user. */
  disconnect: async (forge: ForgeKind): Promise<void> => {
    await api.delete(`/forges/${forge}`)
  },

  /**
   * The current user's own repos on a connected forge (GET /forges/:forge/repos).
   * Throws if that forge isn't connected for this user — callers should check
   * `list()`'s `available`/`connections` first, or catch and fall back.
   */
  myRepos: async (forge: ForgeKind): Promise<ForgeRepo[]> => {
    const { data } = await api.get(`/forges/${forge}/repos`)
    return data.data
  },
}
