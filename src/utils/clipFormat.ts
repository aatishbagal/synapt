import { ClipAccessError, ClipPreview } from '../types';

/** Clips longer than this show their length, since the preview is cut there. */
export const PREVIEW_CHARS = 160;

/** One line of clip text: every run of whitespace, newlines included, becomes one space. */
export function oneLine(text: string): string {
  return text.replace(/\s+/g, ' ').trim();
}

/** "1,240 characters" for clips longer than the preview, otherwise null. */
export function clipLengthLabel(clip: Pick<ClipPreview, 'length' | 'content_truncated'>): string | null {
  if (clip.content_truncated) return `More than ${clip.length.toLocaleString()} characters`;
  if (clip.length <= PREVIEW_CHARS) return null;
  return `${clip.length.toLocaleString()} characters`;
}

/** "just now", "5m ago", "3h ago", "2d ago", then a short date. */
export function relativeTime(iso: string, now: number): string {
  const at = Date.parse(iso);
  if (Number.isNaN(at)) return '';
  const diff = Math.max(0, now - at);
  const minute = 60_000;
  const hour = 60 * minute;
  const day = 24 * hour;
  if (diff < minute) return 'just now';
  if (diff < hour) return `${Math.floor(diff / minute)}m ago`;
  if (diff < day) return `${Math.floor(diff / hour)}h ago`;
  if (diff < 7 * day) return `${Math.floor(diff / day)}d ago`;
  return new Date(at).toLocaleDateString(undefined, { month: 'short', day: 'numeric' });
}

/** The muted second line of a clip row: time, source, length, pinned. */
export function clipMeta(clip: ClipPreview, now: number): string {
  return [
    relativeTime(clip.created_at, now),
    clip.source_label ? oneLine(clip.source_label) : null,
    clipLengthLabel(clip),
    clip.pinned ? 'Pinned' : null,
  ]
    .filter((part): part is string => !!part)
    .join(' | ');
}

/** The typed kind of a clipboard error, or 'other' for anything unexpected. */
export function clipErrorKind(error: unknown): ClipAccessError['kind'] {
  if (typeof error === 'object' && error !== null && 'kind' in error) {
    const kind = (error as { kind: unknown }).kind;
    if (kind === 'not_running' || kind === 'unsupported') return kind;
  }
  return 'other';
}

/** Why clip history could not be listed, in plain words, with what to do next. */
export function clipListError(error: unknown): { title: string; detail: string } {
  switch (clipErrorKind(error)) {
    case 'not_running':
      return {
        title: 'SynaptClip is not running',
        detail: 'Open it to browse your clipboard history here.',
      };
    case 'unsupported':
      return {
        title: 'This version of SynaptClip does not support this yet',
        detail: 'Update SynaptClip.',
      };
    default:
      return {
        title: 'Could not read your clipboard history',
        detail: 'Check that SynaptClip is open, then keep typing to try again.',
      };
  }
}

/** Why a clip could not be copied, as one sentence for an inline error. */
export function clipCopyError(error: unknown): string {
  switch (clipErrorKind(error)) {
    case 'not_running':
      return 'SynaptClip is not running. Open it, then press Enter again.';
    case 'unsupported':
      return 'This version of SynaptClip cannot copy from here yet. Update SynaptClip.';
    default:
      return 'Could not copy this clip. It may have been deleted in SynaptClip. Keep typing to refresh the list, then try again.';
  }
}

/** The empty state when a listing worked but has no clips. */
export function clipEmptyMessage(query: string): { title: string; detail: string } {
  return query.length === 0
    ? { title: 'Your clipboard history is empty', detail: 'Copy something and it will appear here.' }
    : { title: `No clips match \u201c${query}\u201d`, detail: 'Check the spelling, or type fewer words.' };
}
