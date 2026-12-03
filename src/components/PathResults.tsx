import React from 'react';
import { EmptyState } from './EmptyState';
import { PathEntryList } from './PathEntryList';
import { DeviceOption, PathEntry, PathListing } from '../types';
import { pathMessage, truncatedCaption } from '../utils/pathMessages';

interface Props {
  /** The listing on screen: the newest answer, possibly for older input. */
  listing: PathListing | null;
  /** The current input's request failed outright. */
  failed: boolean;
  selectedIndex: number;
  onChoose: (entry: PathEntry) => void;
  onHover: (index: number) => void;
  /** Set the input, for the "Go to" action of an error state. */
  onNavigate: (input: string) => void;
  expandedPath: string | null;
  expandedActionIndex: number;
  onActionHover: (index: number) => void;
  onActionExecute: (path: string, actionIndex: number) => void;
  sendToDevicesPath: string | null;
  devices: DeviceOption[];
  onCloseSendToDevices: () => void;
}

/** The body of path search: rows, or a plain explanation of why there are none. */
export const PathResults: React.FC<Props> = ({ listing, failed, onNavigate, ...list }) => {
  if (failed) {
    return (
      <p role="alert" className="error-text px-4 py-2">
        Synapt could not list this folder. Try again, or check the path.
      </p>
    );
  }
  if (!listing) return null;

  const message = pathMessage(listing);
  if (message) {
    return (
      <EmptyState
        title={message.title}
        detail={message.detail}
        action={
          message.action && (
            <button
              type="button"
              onMouseDown={e => e.preventDefault()}
              onClick={() => message.action && onNavigate(message.action.input)}
              className="btn btn-secondary"
            >
              {message.action.label}
            </button>
          )
        }
      />
    );
  }

  const caption = truncatedCaption(listing);
  return (
    <>
      {listing.ambiguous && (
        <p className="text-xs px-4 py-2" style={{ color: 'var(--muted)' }}>
          Several indexed folders have this name. Choose one.
        </p>
      )}
      <PathEntryList entries={listing.entries} {...list} />
      {caption && (
        <p className="text-xs px-4 py-2" style={{ color: 'var(--muted)' }} aria-live="polite">
          {caption}
        </p>
      )}
    </>
  );
};
