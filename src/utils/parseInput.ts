import { ParsedInput } from '../types';

/**
 * Input mode detection for the overlay. Pure and independent of the OS: path
 * detection goes by shape only, so Unix, `~` and Windows forms are all
 * recognised on every platform and the backend applies the real rules.
 *
 * Precedence:
 * 1. A device chosen with the @ picker: every keystroke is a remote query.
 * 2. `@settings` opens Settings.
 * 3. `clip:` at the start (any case): SynaptClip history.
 * 4. A path shape: path search.
 * 5. `@` at the start: device picker.
 * 6. Something that looks like a calculation.
 * 7. Everything else: normal search.
 */

const CLIP_PREFIX = 'clip:';

function looksLikeExpression(s: string): boolean {
  const hasDigit = /[0-9]/.test(s);
  const hasOp =
    /[+*/(]/.test(s) ||
    (s.match(/-/g) || []).length > 1 ||
    (s.includes('-') && !/^-/.test(s.trim()));
  return hasDigit && hasOp;
}

/**
 * Whether input starts like a path: `/` or `\` (absolute, or a Windows network
 * share), `~` alone or followed by a separator, or a drive letter, colon and
 * separator. A leading quote, as pasted from a terminal, is skipped first. A
 * bare `C:` is not a path, so it stays an ordinary search.
 */
export function looksLikePath(raw: string): boolean {
  const text = raw.startsWith('"') || raw.startsWith("'") ? raw.slice(1) : raw;
  if (text.startsWith('/') || text.startsWith('\\')) return true;
  if (text === '~' || text.startsWith('~/') || text.startsWith('~\\')) return true;
  return /^[A-Za-z]:[\\/]/.test(text);
}

/** Whether input asks for SynaptClip history (`clip:` in any case). */
export function isClipInput(raw: string): boolean {
  return raw.slice(0, CLIP_PREFIX.length).toLowerCase() === CLIP_PREFIX;
}

export function parseInput(raw: string, hasSelectedDevice = false): ParsedInput {
  // Once a device is selected via the @ picker, the device tag owns the target
  // and every keystroke is a remote query; no prefix detection applies.
  if (hasSelectedDevice) {
    return { raw, mode: 'remote', query: raw.trim(), deviceName: null };
  }
  if (raw.toLowerCase().startsWith('@settings')) {
    return { raw, mode: 'settings', query: '', deviceName: null };
  }
  if (isClipInput(raw)) {
    return { raw, mode: 'clip', query: raw.slice(CLIP_PREFIX.length).trim(), deviceName: null };
  }
  // The whole input is the path; the backend splits it.
  if (looksLikePath(raw)) {
    return { raw, mode: 'path', query: raw, deviceName: null };
  }
  if (raw.startsWith('@')) {
    const rest = raw.slice(1);
    const spaceIdx = rest.indexOf(' ');
    if (spaceIdx === -1) {
      return { raw, mode: 'remote', query: '', deviceName: rest };
    }
    return {
      raw,
      mode: 'remote',
      query: rest.slice(spaceIdx + 1).trim(),
      deviceName: rest.slice(0, spaceIdx),
    };
  }
  if (looksLikeExpression(raw)) {
    return { raw, mode: 'calc', query: raw.trim(), deviceName: null };
  }
  return { raw, mode: 'local', query: raw.trim(), deviceName: null };
}
