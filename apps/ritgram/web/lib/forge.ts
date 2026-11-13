/**
 * Shared forge helpers — small utilities so every repo card/link/badge in
 * the UI treats Gitea (Rithub, our own code host at git.ereboslab.com) as a
 * first-class forge alongside GitHub, instead of assuming GitHub everywhere
 * (plan §5.4).
 */

export type ForgeKind = 'github' | 'gitea'

/** Human label for a forge, used in badges and "View on X" links. */
export function forgeLabel(forge: string | null | undefined): string {
  return forge === 'gitea' ? 'Rithub' : 'GitHub'
}

/** True when the forge value is our own Gitea instance. */
export function isGitea(forge: string | null | undefined): boolean {
  return forge === 'gitea'
}

/** Short badge text shown next to a repo name/card for a non-GitHub forge. */
export function forgeBadgeText(forge: string | null | undefined): string | null {
  return isGitea(forge) ? 'Rithub' : null
}
