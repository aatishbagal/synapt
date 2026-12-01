/**
 * Types and rules for the app update check. The backend caches every check
 * (startup, daily and the Settings button), so screens read that cache with
 * get_update_status instead of going to the network. Same logic in Synapt and
 * SynaptClip.
 */

/** An update offered by the endpoint, from check_for_update or update-available. */
export interface UpdateInfo {
  version: string;
  current: string;
  notes: string;
}

/** What the most recent check concluded. */
export type UpdateOutcome =
  | { kind: 'available' }
  | { kind: 'up_to_date' }
  | { kind: 'failed'; error: string };

/** The cached update check, from get_update_status. Reading it makes no network call. */
export interface UpdateStatus {
  current: string;
  /** Newest update found; kept when a later check fails. */
  found: UpdateInfo | null;
  /** Null before the first check. */
  outcome: UpdateOutcome | null;
  /** Unix seconds of the last check, successful or not. */
  checked_at: number | null;
  /** True when no check has succeeded recently (6 hours), so Settings checks again. */
  stale: boolean;
}

/** Settings key holding the version whose home screen notice was dismissed. */
export const UPDATE_NOTICE_DISMISSED_KEY = 'update_notice_dismissed_version';

const CHECK_FAILED = 'Could not check for updates. Check your internet connection and try again.';
const INSTALL_FAILED =
  'The update could not be installed. Check your internet connection and try again, or install it later from Settings.';

/**
 * Plain sentence for a failed update check. The shared error mapper is
 * written for device transfers and would blame "the other device", so update
 * failures always use this sentence. The raw error goes to the console.
 */
export function updateCheckError(error?: unknown): string {
  if (error !== undefined) console.error('Update check failed:', error);
  return CHECK_FAILED;
}

/** Plain sentence for a failed install, logging the raw error. */
export function updateInstallError(error: unknown): string {
  console.error('Update install failed:', error);
  return INSTALL_FAILED;
}

/** Numeric parts of a version such as "0.6.4" or "v1.2.0-beta.1", or null when unreadable. */
function versionParts(version: string): number[] | null {
  const core = version.trim().replace(/^v/i, '').split(/[-+]/)[0] ?? '';
  const parts = core.split('.').map(part => Number(part));
  return parts.length > 0 && parts.every(n => Number.isInteger(n) && n >= 0) ? parts : null;
}

/** Positive when a is newer than b, negative when older, 0 when equal, null when either is unreadable. */
export function compareVersions(a: string, b: string): number | null {
  const pa = versionParts(a);
  const pb = versionParts(b);
  if (!pa || !pb) return null;
  for (let i = 0; i < Math.max(pa.length, pb.length); i++) {
    const diff = (pa[i] ?? 0) - (pb[i] ?? 0);
    if (diff !== 0) return diff;
  }
  return 0;
}

/**
 * Whether the home screen notice should show for the found version. Once a
 * version is dismissed the notice stays hidden for it and anything older, and
 * comes back only for a newer version. Pure, so it can be tested on its own.
 */
export function shouldShowUpdateNotice(found: string | null, dismissed: string | null): boolean {
  if (!found) return false;
  if (!dismissed) return true;
  const order = compareVersions(found, dismissed);
  return order === null ? found !== dismissed : order > 0;
}
