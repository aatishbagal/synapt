import React, { useEffect, useRef } from 'react';
import { motion, AnimatePresence } from 'motion/react';
import { AppIcon } from './AppIcon';
import { InlineConfirm } from './InlineConfirm';
import { DeviceMultiSelect } from './DeviceMultiSelect';
import { FileActionsMenu } from './FileActionsMenu';
import { FileIcon, FolderIcon } from './FileGlyphs';
import { SearchResult, DeviceOption } from '../types';
import { RESULT_ITEM } from '../animations';

interface Props {
  results: SearchResult[];
  selectedIndex: number;
  onSelect: (result: SearchResult) => void;
  onHover: (index: number) => void;
  confirmingPath?: string | null;
  confirmMessage?: string;
  confirmLabel?: string;
  onConfirmTransfer?: () => void;
  onCancelTransfer?: () => void;
  expandedPath?: string | null;
  expandedActionIndex?: number;
  onActionHover?: (index: number) => void;
  onActionExecute?: (path: string, actionIndex: number) => void;
  sendToDevicesPath?: string | null;
  devices?: DeviceOption[];
  onCloseSendToDevices?: () => void;
  resultsAreFolders?: boolean;
}

// Only the first rows stagger in; later rows start at once so a long list
// never makes the user wait for the entrance to finish.
const STAGGER_CAP = 6;

function isRemote(source: SearchResult['source']): source is { Remote: { device_name: string } } {
  return typeof source === 'object' && 'Remote' in source;
}

function sourceLabel(source: SearchResult['source']): string {
  return isRemote(source) ? source.Remote.device_name : 'Local';
}

export const ResultList: React.FC<Props> = ({
  results,
  selectedIndex,
  onSelect,
  onHover,
  confirmingPath,
  confirmMessage,
  confirmLabel,
  onConfirmTransfer,
  onCancelTransfer,
  expandedPath,
  expandedActionIndex = 0,
  onActionHover,
  onActionExecute,
  sendToDevicesPath,
  devices = [],
  onCloseSendToDevices,
  resultsAreFolders = false,
}) => {
  const selectedRowRef = useRef<HTMLDivElement>(null);

  // Keep the keyboard-selected row within the scroll viewport. 'nearest' is a
  // no-op when the row is already fully visible, so mouse hover never scrolls.
  useEffect(() => {
    selectedRowRef.current?.scrollIntoView({ block: 'nearest' });
  }, [selectedIndex]);

  // An action menu opens under its row; bring the row and its menu into view.
  useEffect(() => {
    if (expandedPath) selectedRowRef.current?.parentElement?.scrollIntoView({ block: 'nearest' });
  }, [expandedPath]);

  // popLayout pops removed rows out of flow, so the wrapper must be positioned.
  return (
    <div role="listbox" aria-label="Results" style={{ position: 'relative' }}>
      <AnimatePresence mode="popLayout">
        {results.map((result, index) => {
          const selected = index === selectedIndex;
          const isApp = result.result_type === 'App';
          const remote = isRemote(result.source);
          const confirming = confirmingPath != null && result.path === confirmingPath;
          const expanded = expandedPath != null && result.path === expandedPath;
          const sending = sendToDevicesPath != null && result.path === sendToDevicesPath;
          // Keyed by identity rather than position so a row that survives a
          // query change keeps its place instead of re-running the entrance.
          return (
            <motion.div
              key={`${sourceLabel(result.source)}:${result.path}`}
              {...RESULT_ITEM(index < STAGGER_CAP ? index : 0)}
            >
              <div
                ref={selected ? selectedRowRef : undefined}
                onClick={() => onSelect(result)}
                // Mouse movement, not mouseenter, so rows sliding in under a
                // still pointer do not steal the highlight.
                onMouseMove={() => {
                  if (!selected) onHover(index);
                }}
                role="option"
                aria-selected={selected}
                data-selected={selected}
                className="list-row flex items-center justify-between gap-2"
                style={{ position: 'relative' }}
              >
                <AnimatePresence>
                  {confirming && (
                    <InlineConfirm
                      key="confirm"
                      message={confirmMessage ?? ''}
                      confirmLabel={confirmLabel}
                      onConfirm={() => onConfirmTransfer?.()}
                      onCancel={() => onCancelTransfer?.()}
                    />
                  )}
                </AnimatePresence>
                <div className="flex items-center flex-1 min-w-0 gap-3">
                  {isApp ? (
                    <AppIcon iconPath={result.icon_path} size={20} />
                  ) : (
                    <span
                      className="flex items-center justify-center shrink-0"
                      style={{ width: 20, height: 20 }}
                    >
                      {resultsAreFolders ? <FolderIcon /> : <FileIcon />}
                    </span>
                  )}
                  <div className="flex-1 min-w-0 flex flex-col">
                    <span
                      className="truncate text-[13px]"
                      style={{ color: 'var(--text)', fontWeight: isApp ? 500 : 400 }}
                    >
                      {result.name}
                    </span>
                    <span className="truncate text-xs" style={{ color: 'var(--muted)' }}>
                      {isApp ? 'Application' : result.path}
                    </span>
                  </div>
                </div>
                {!isApp && (
                  // Plain text label, not a badge: where the file lives.
                  <span
                    className="text-xs shrink-0"
                    style={{ color: remote ? 'var(--text)' : 'var(--muted)' }}
                  >
                    {sourceLabel(result.source)}
                  </span>
                )}
              </div>

              {expanded && !sending && (
                <FileActionsMenu
                  name={result.name}
                  path={result.path}
                  selectedIndex={expandedActionIndex}
                  onHover={i => onActionHover?.(i)}
                  onExecute={(path, i) => onActionExecute?.(path, i)}
                />
              )}

              {sending && (
                <DeviceMultiSelect
                  devices={devices}
                  filePath={result.path}
                  onClose={() => onCloseSendToDevices?.()}
                />
              )}
            </motion.div>
          );
        })}
      </AnimatePresence>
    </div>
  );
};
