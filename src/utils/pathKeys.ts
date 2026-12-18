import { PathEntry, PathListing } from '../types';

/**
 * Pure key decisions for terminal-style path search. Paths are never split or
 * joined here: every new input is a completion string the backend returned,
 * so separators, drives and `~` need no special cases.
 */

/** Whether an answer belongs to the input the user sees now. */
export function isCurrentListing(listing: PathListing | null, input: string): listing is PathListing {
  return listing !== null && listing.input === input;
}

/**
 * Whether the part after the last separator is empty, by shape only: the
 * input ends in `/` or `\`, or is a bare `~`. A trailing quote from a pasted
 * path is ignored.
 */
export function filterIsEmpty(input: string): boolean {
  const text = input.replace(/["']$/, '');
  return text === '~' || /[\\/]$/.test(text);
}

/**
 * The row highlighted when a listing arrives: the first entry while a name is
 * being typed, so Enter and Tab act like shell completion, and nothing when
 * the input ends in a separator, so a folder's contents are browsed first.
 */
export function initialPathSelection(input: string, listing: PathListing): number {
  if (listing.entries.length === 0 || filterIsEmpty(input)) return -1;
  return 0;
}

/**
 * Where Backspace goes when the filter part is empty: the folder above. When
 * the typed path failed partway, that is the deepest folder that did resolve.
 * Returns null when Backspace should edit text normally: a name is being
 * typed, the answer is stale, or there is nothing above.
 */
export function goUpTarget(input: string, listing: PathListing | null): string | null {
  if (!filterIsEmpty(input) || !isCurrentListing(listing, input)) return null;
  // A file typed as a folder: Backspace removes the separator, which is what
  // the message on screen tells the user to do.
  if (listing.error === 'not_a_directory') return null;
  if (listing.error !== null) {
    const deepest = listing.breadcrumb[listing.breadcrumb.length - 1];
    return deepest && deepest.completion !== input ? deepest.completion : null;
  }
  return listing.parent_completion;
}

/**
 * The completion Tab applies: the highlighted entry, or the only entry when
 * nothing is highlighted. Null means Tab keeps its normal focus behaviour.
 */
export function tabCompletion(
  input: string,
  listing: PathListing | null,
  selectedIndex: number,
): string | null {
  if (!isCurrentListing(listing, input)) return null;
  const entry: PathEntry | undefined =
    listing.entries[selectedIndex] ?? (listing.entries.length === 1 ? listing.entries[0] : undefined);
  if (!entry || entry.completion === input) return null;
  return entry.completion;
}

/**
 * What typing a separator does. It accepts the highlighted folder only when
 * the user moved the highlight with the arrow keys, and only when the key is
 * the separator that folder's completion ends in; otherwise the key is typed
 * as a literal character, so nothing is completed behind the user's back.
 */
export function separatorAccept(
  key: string,
  input: string,
  listing: PathListing | null,
  selectedIndex: number,
  arrowMoved: boolean,
): string | null {
  if (!arrowMoved || (key !== '/' && key !== '\\')) return null;
  if (!isCurrentListing(listing, input)) return null;
  const entry = listing.entries[selectedIndex];
  if (!entry || !entry.is_dir || !entry.completion.endsWith(key)) return null;
  return entry.completion;
}
