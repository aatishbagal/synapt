import { PathListing } from '../types';
import { filterIsEmpty } from './pathKeys';

/** A plain-language state for a path listing with nothing to show. */
export interface PathMessage {
  title: string;
  detail: string;
  /** A folder to offer instead, as a label and the input that lists it. */
  action?: { label: string; input: string };
}

const quote = (text: string) => `\u201c${text}\u201d`;

/**
 * What to say when a listing has no rows: why it failed, or that the folder
 * is empty or has no matches. Null when there are rows to show. Never
 * includes a raw backend error.
 */
export function pathMessage(listing: PathListing): PathMessage | null {
  const crumbs = listing.breadcrumb;
  const deepest = crumbs[crumbs.length - 1];
  const above = crumbs[crumbs.length - 2];
  const goTo = (crumb: typeof deepest | undefined) =>
    crumb && crumb.completion !== listing.input
      ? { label: `Go to ${crumb.name}`, input: crumb.completion }
      : undefined;
  const segment = listing.failed_segment;

  switch (listing.error) {
    case 'not_found':
      if (segment && deepest) {
        return {
          title: `No folder named ${quote(segment)} in ${deepest.name}`,
          detail: 'Check the spelling, or go to the folder that exists.',
          action: goTo(deepest),
        };
      }
      return {
        title: 'That folder could not be found',
        detail: listing.exact
          ? 'Check the quoted path, or remove the quotes to match folder names loosely.'
          : 'Check the path and try again.',
      };
    case 'not_a_directory':
      return {
        title: segment ? `${quote(segment)} is a file, not a folder` : 'That is a file, not a folder',
        detail: 'Remove the separator after the file name to see the file.',
        action: goTo(deepest),
      };
    case 'permission_denied': {
      // A segment that failed lives inside the deepest folder; otherwise the
      // deepest folder is the one that could not be read.
      const name = segment ?? deepest?.name ?? 'this folder';
      return {
        title: `Synapt cannot read ${name}`,
        detail:
          'Your system has not allowed Synapt to open it. Choose another folder, or allow access in your system privacy settings.',
        action: goTo(segment ? deepest : above),
      };
    }
    case 'other':
      return {
        title: 'Synapt cannot list this path',
        detail: 'Start with / for the top of your disk, or ~ for your home folder.',
      };
    case null:
      break;
  }

  if (listing.entries.length > 0) return null;
  const folder = deepest?.name ?? 'This folder';
  return filterIsEmpty(listing.input)
    ? { title: `${folder} is empty`, detail: 'Press Backspace to go up a folder.' }
    : { title: `No matches in ${folder}`, detail: 'Check the spelling, or keep typing a different name.' };
}

/** The muted line under a cut-short listing, or null when nothing was left out. */
export function truncatedCaption(listing: PathListing): string | null {
  if (!listing.truncated) return null;
  const shown = listing.entries.length.toLocaleString();
  return listing.total > listing.entries.length
    ? `Showing ${shown} of ${listing.total.toLocaleString()}. Keep typing to narrow.`
    : `Showing the first ${shown}. Keep typing to narrow.`;
}
