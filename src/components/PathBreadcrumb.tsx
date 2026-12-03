import React from 'react';
import { ChevronRight } from 'lucide-react';
import { PathCrumb } from '../types';

interface Props {
  crumbs: PathCrumb[];
  /** Set the input to a folder's completion string. */
  onNavigate: (completion: string) => void;
  /** Return focus to the search input. */
  onEscape: () => void;
}

/** Segments shown on each side of the gap on a long path. */
const HEAD = 1;
const TAIL = 3;

/**
 * The folder being listed, as plain text segments. Each segment is a button
 * that lists that folder. Long paths drop their middle segments, so the start
 * and the current folder stay visible; the full path is in the row's title.
 */
export const PathBreadcrumb: React.FC<Props> = ({ crumbs, onNavigate, onEscape }) => {
  if (crumbs.length === 0) return null;
  const hidden = crumbs.length > HEAD + TAIL + 1;
  const shown: (PathCrumb | null)[] = hidden
    ? [...crumbs.slice(0, HEAD), null, ...crumbs.slice(crumbs.length - TAIL)]
    : crumbs;
  const current = crumbs[crumbs.length - 1];

  return (
    <nav
      aria-label="Folder path"
      title={current.path}
      className="flex items-center min-w-0 px-4 shrink-0 text-xs"
      style={{ height: 24, color: 'var(--muted)' }}
    >
      {shown.map((crumb, index) => {
        const separator =
          index > 0 ? <ChevronRight size={12} aria-hidden className="shrink-0" style={{ margin: '0 4px' }} /> : null;
        if (crumb === null) {
          return (
            <React.Fragment key="gap">
              {separator}
              <span className="shrink-0" aria-label="Folders left out">
                ...
              </span>
            </React.Fragment>
          );
        }
        const isCurrent = crumb === current;
        return (
          <React.Fragment key={crumb.path}>
            {separator}
            <button
              type="button"
              // Keep the caret in the search input when clicked with a mouse.
              onMouseDown={e => e.preventDefault()}
              onClick={() => onNavigate(crumb.completion)}
              onKeyDown={e => {
                if (e.key === 'Escape') {
                  e.preventDefault();
                  onEscape();
                }
              }}
              aria-current={isCurrent ? 'location' : undefined}
              aria-label={isCurrent ? `${crumb.name}, current folder` : `Go to ${crumb.name}`}
              className={`truncate rounded hover:underline ${isCurrent ? 'shrink-0' : 'min-w-0'}`}
              style={{
                maxWidth: isCurrent ? '50%' : 160,
                color: isCurrent ? 'var(--text)' : 'var(--muted)',
              }}
            >
              {crumb.name}
            </button>
          </React.Fragment>
        );
      })}
    </nav>
  );
};
