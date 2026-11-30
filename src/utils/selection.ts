import { SearchResult } from '../types';

/** Pure decisions for which result row is highlighted when results change. */

/** The "Select first result" preference. */
export type AutoSelectMode = 'any' | 'apps' | 'off';

/** Settings key for the "Select first result" preference. */
export const AUTO_SELECT_KEY = 'auto_select_first';

/** Default when nothing is stored: highlight the top result only if it is an app. */
export const DEFAULT_AUTO_SELECT: AutoSelectMode = 'apps';

/** Read a stored setting value, falling back to the default for anything unknown. */
export function parseAutoSelect(value: string | null | undefined): AutoSelectMode {
  return value === 'any' || value === 'apps' || value === 'off' ? value : DEFAULT_AUTO_SELECT;
}

/** Stable identity for a result row, so a selection can follow it across re-sorts. */
export function resultKey(result: SearchResult): string {
  return `${result.result_type}:${result.path}`;
}

/**
 * Whether the top result should be highlighted automatically. Never in remote
 * device mode, where every action goes through a confirmation anyway.
 */
export function shouldAutoSelect(
  results: SearchResult[],
  mode: AutoSelectMode,
  remote: boolean,
): boolean {
  const top = results[0];
  if (!top || remote) return false;
  if (mode === 'any') return true;
  if (mode === 'apps') return top.result_type === 'App';
  return false;
}

export interface SelectionInput {
  results: SearchResult[];
  mode: AutoSelectMode;
  remote: boolean;
  /** True once the user has moved the highlight since the query last changed. */
  userMoved: boolean;
  /** Identity of the row the user highlighted, if any. */
  userSelectedKey: string | null;
}

/**
 * The highlighted index for a newly arrived result set. A highlight the user
 * placed follows its row (or clears if the row is gone) so it never jumps to a
 * different row under the cursor; otherwise the auto-select rule decides, and
 * -1 means nothing is highlighted.
 */
export function selectionForResults(input: SelectionInput): number {
  const { results, mode, remote, userMoved, userSelectedKey } = input;
  if (userMoved) {
    if (userSelectedKey === null) return -1;
    return results.findIndex(r => resultKey(r) === userSelectedKey);
  }
  return shouldAutoSelect(results, mode, remote) ? 0 : -1;
}
