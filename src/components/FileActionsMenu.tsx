import React from 'react';

/** The right-arrow actions for a local file, in the order their indexes run. */
export const FILE_ACTIONS = ['Open', 'Reveal in file manager', 'Send to devices'] as const;

interface Props {
  /** File name, for the menu's accessible name. */
  name: string;
  path: string;
  selectedIndex: number;
  onHover: (index: number) => void;
  onExecute: (path: string, actionIndex: number) => void;
}

/** The action menu attached under a file row, driven from the search input. */
export const FileActionsMenu: React.FC<Props> = ({ name, path, selectedIndex, onHover, onExecute }) => (
  <div
    role="menu"
    aria-label={`Actions for ${name}`}
    style={{
      backgroundColor: 'var(--surface)',
      borderRadius: '0 0 8px 8px',
      padding: '4px 0',
    }}
  >
    {FILE_ACTIONS.map((label, actionIndex) => {
      const actionSelected = actionIndex === selectedIndex;
      return (
        <div
          key={label}
          role="menuitem"
          aria-current={actionSelected}
          onMouseEnter={() => onHover(actionIndex)}
          onClick={e => {
            e.stopPropagation();
            onExecute(path, actionIndex);
          }}
          // Left padding lines the label up with the row text above.
          className="cursor-pointer transition-colors"
          style={{
            padding: '8px 16px 8px 48px',
            fontSize: '13px',
            color: actionSelected ? 'var(--accent)' : 'var(--text)',
            backgroundColor: actionSelected ? 'var(--surface-hover)' : 'transparent',
          }}
        >
          {label}
        </div>
      );
    })}
  </div>
);
