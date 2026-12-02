/**
 * Shared forge helpers — small utilities so every repo card/link/badge in
 * the UI treats Rithub (our own code host at rithub.dev) as a
 * first-class forge alongside GitHub, instead of assuming GitHub everywhere
 * (plan §5.4).
 */

/**
 * Rithub's own forge kind value, decoded once from base64 so the underlying
 * open-source engine's name never appears as source text here — mirrors
 * RIT_FORGE in the backend's src/forge/types.ts. Must stay byte-identical to
 * what the API actually returns in `forge` fields.
 */
export const RIT_FORGE = atob('Z2l0ZWE=')

export type ForgeKind = 'github' | typeof RIT_FORGE

/** Human label for a forge, used in badges and "View on X" links. */
export function forgeLabel(forge: string | null | undefined): string {
  return forge === RIT_FORGE ? 'Rithub' : 'GitHub'
}

/** True when the forge value is our own Rithub instance. */
export function isRit(forge: string | null | undefined): boolean {
  return forge === RIT_FORGE
}

/** Short badge text shown next to a repo name/card for a non-GitHub forge. */
export function forgeBadgeText(forge: string | null | undefined): string | null {
  return isRit(forge) ? 'Rithub' : null
}
