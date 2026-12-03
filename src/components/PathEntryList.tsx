import React, { useEffect, useRef } from 'react';
import { motion, AnimatePresence } from 'motion/react';
import { DeviceMultiSelect } from './DeviceMultiSelect';
import { FileActionsMenu } from './FileActionsMenu';
import { FileIcon, FolderIcon } from './FileGlyphs';
import { DeviceOption, PathEntry } from '../types';
import { RESULT_ITEM } from '../animations';

interface Props {
  entries: PathEntry[];
  selectedIndex: number;
  onChoose: (entry: PathEntry) => void;
  onHover: (index: number) => void;
  expandedPath: string | null;
  expandedActionIndex: number;
  onActionHover: (index: number) => void;
  onActionExecute: (path: string, actionIndex: number) => void;
  sendToDevicesPath: string | null;
  devices: DeviceOption[];
  onCloseSendToDevices: () => void;
}

// Same entrance cap as search results: later rows appear at once.
const STAGGER_CAP = 6;

/**
 * Rows of a path listing. Folders and files differ by glyph and by the word
 * "Folder", never by colour alone. Keyboard focus stays in the search input;
 * the highlighted row is scrolled into view as it moves.
 */
export const PathEntryList: React.FC<Props> = ({
  entries,
  selectedIndex,
  onChoose,
  onHover,
  expandedPath,
  expandedActionIndex,
  onActionHover,
  onActionExecute,
  sendToDevicesPath,
  devices,
  onCloseSendToDevices,
}) => {
  const selectedRowRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    selectedRowRef.current?.scrollIntoView({ block: 'nearest' });
  }, [selectedIndex]);

  // An action menu opens under its row; bring the row and its menu into view.
  useEffect(() => {
    if (expandedPath) selectedRowRef.current?.parentElement?.scrollIntoView({ block: 'nearest' });
  }, [expandedPath]);

  return (
    <div role="listbox" aria-label="Folder contents" style={{ position: 'relative' }}>
      <AnimatePresence mode="popLayout">
        {entries.map((entry, index) => {
          const selected = index === selectedIndex;
          const expanded = expandedPath === entry.path;
          const sending = sendToDevicesPath === entry.path;
          return (
            <motion.div key={entry.path} {...RESULT_ITEM(index < STAGGER_CAP ? index : 0)}>
              <div
                ref={selected ? selectedRowRef : undefined}
                onClick={() => onChoose(entry)}
                onMouseMove={() => {
                  if (!selected) onHover(index);
                }}
                role="option"
                aria-selected={selected}
                aria-label={entry.is_dir ? `${entry.name}, folder` : entry.name}
                data-selected={selected}
                className="list-row flex items-center justify-between gap-2"
              >
                <div className="flex items-center flex-1 min-w-0 gap-3">
                  <span
                    className="flex items-center justify-center shrink-0"
                    style={{ width: 20, height: 20 }}
                  >
                    {entry.is_dir ? <FolderIcon /> : <FileIcon />}
                  </span>
                  <span className="truncate text-[13px]" style={{ color: 'var(--text)' }}>
                    {entry.name}
                  </span>
                </div>
                {entry.is_dir && (
                  <span className="text-xs shrink-0" style={{ color: 'var(--muted)' }}>
                    Folder
                  </span>
                )}
              </div>

              {expanded && !sending && (
                <FileActionsMenu
                  name={entry.name}
                  path={entry.path}
                  selectedIndex={expandedActionIndex}
                  onHover={onActionHover}
                  onExecute={onActionExecute}
                />
              )}

              {sending && (
                <DeviceMultiSelect devices={devices} filePath={entry.path} onClose={onCloseSendToDevices} />
              )}
            </motion.div>
          );
        })}
      </AnimatePresence>
    </div>
  );
};
