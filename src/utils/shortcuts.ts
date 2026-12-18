/**
 * The keyboard shortcut guide's content. Each entry was checked against the
 * overlay's key handling; change this list whenever a shortcut changes, so
 * the guide cannot drift from the code.
 */

export interface Shortcut {
  /** What the shortcut does. */
  description: string;
  /** The key or text to type, shown as plain monospace text. */
  keys: string;
}

export interface ShortcutGroup {
  title: string;
  shortcuts: Shortcut[];
}

/** Whether this is a Mac, for modifier names (Command, Option, Control). */
export function isMacPlatform(userAgent: string): boolean {
  return /Mac|iPhone|iPad/.test(userAgent);
}

/** Platform names for each modifier a stored hotkey can contain. */
function modifierName(token: string, mac: boolean): string | null {
  switch (token.toLowerCase()) {
    case 'ctrl':
    case 'control':
      return mac ? 'Control' : 'Ctrl';
    case 'alt':
    case 'option':
      return mac ? 'Option' : 'Alt';
    case 'shift':
      return 'Shift';
    case 'super':
    case 'meta':
    case 'cmd':
    case 'command':
    case 'cmdorctrl':
      return mac ? 'Command' : token.toLowerCase() === 'cmdorctrl' ? 'Ctrl' : 'Super';
    default:
      return null;
  }
}

/** A stored hotkey such as `ctrl+space` as `Control+Space` on a Mac or `Ctrl+Space` elsewhere. */
export function formatHotkey(hotkey: string, mac: boolean): string {
  return hotkey
    .split('+')
    .map(part => part.trim())
    .filter(part => part.length > 0)
    .map(part => {
      const modifier = modifierName(part, mac);
      if (modifier) return modifier;
      return part.length <= 2 ? part.toUpperCase() : part.charAt(0).toUpperCase() + part.slice(1).toLowerCase();
    })
    .join('+');
}

/**
 * The guide's groups. `hotkey` is the formatted global hotkey, or null when
 * none is set.
 */
export function shortcutGroups(hotkey: string | null): ShortcutGroup[] {
  return [
    {
      title: 'Search',
      shortcuts: [
        { description: 'Search files and apps', keys: 'Type' },
        { description: 'Browse folders and paths', keys: '/' },
        { description: 'Browse your home folder', keys: '~' },
        { description: 'Search another device', keys: '@' },
        { description: 'Search your clipboard history', keys: 'clip:' },
        { description: 'Calculate', keys: '45 * 12' },
        { description: 'Open Settings', keys: '@settings' },
      ],
    },
    {
      title: 'Moving',
      shortcuts: [
        { description: 'Move through results', keys: 'Up / Down' },
        { description: 'Open, list a folder, or copy a clip', keys: 'Enter' },
        { description: 'Complete a path', keys: 'Tab' },
        { description: 'Go up a folder when the path ends in a separator', keys: 'Backspace' },
        { description: 'Show actions for a file', keys: 'Right' },
        { description: 'Close file actions', keys: 'Left' },
        { description: 'Pick a different device when the search is empty', keys: 'Backspace' },
        { description: 'Close a menu, or hide Synapt', keys: 'Escape' },
      ],
    },
    {
      title: 'Window',
      shortcuts: [
        { description: 'Show or hide Synapt from anywhere', keys: hotkey ?? 'Not set' },
        { description: 'Show these shortcuts when the search is empty', keys: '?' },
      ],
    },
  ];
}
