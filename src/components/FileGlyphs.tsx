import React from 'react';

/** Generic 16x16 document glyph with a folded top-right corner, for file rows. */
export function FileIcon(): React.ReactElement {
  return (
    <svg width={16} height={16} viewBox="0 0 16 16" fill="none" style={{ flexShrink: 0 }} aria-hidden>
      <path
        d="M4 2H9L12 5V14H4Z"
        stroke="var(--muted)"
        strokeWidth="1.2"
        strokeLinejoin="round"
      />
      <path d="M9 2V5H12" stroke="var(--muted)" strokeWidth="1.2" strokeLinejoin="round" />
    </svg>
  );
}

/** 16x16 folder glyph with a tab, for folder rows. */
export function FolderIcon(): React.ReactElement {
  return (
    <svg width={16} height={16} viewBox="0 0 16 16" fill="none" style={{ flexShrink: 0 }} aria-hidden>
      <path
        d="M2 4.5C2 3.7 2.7 3 3.5 3H6L7.5 4.5H12.5C13.3 4.5 14 5.2 14 6V11.5C14 12.3 13.3 13 12.5 13H3.5C2.7 13 2 12.3 2 11.5V4.5Z"
        stroke="var(--muted)"
        strokeWidth="1.2"
        strokeLinejoin="round"
      />
    </svg>
  );
}
