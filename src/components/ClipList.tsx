import React, { useEffect, useRef } from 'react';
import { motion, AnimatePresence } from 'motion/react';
import { ClipPreview } from '../types';
import { RESULT_ITEM } from '../animations';
import { clipMeta, oneLine } from '../utils/clipFormat';

interface Props {
  clips: ClipPreview[];
  selectedIndex: number;
  onChoose: (clip: ClipPreview) => void;
  onHover: (index: number) => void;
}

const STAGGER_CAP = 6;

/**
 * SynaptClip history rows: a one-line preview, then time, source, length and
 * pinned state as plain muted text. Focus stays in the search input.
 */
export const ClipList: React.FC<Props> = ({ clips, selectedIndex, onChoose, onHover }) => {
  const selectedRowRef = useRef<HTMLDivElement>(null);
  const now = Date.now();

  useEffect(() => {
    selectedRowRef.current?.scrollIntoView({ block: 'nearest' });
  }, [selectedIndex]);

  return (
    <div role="listbox" aria-label="Clipboard history" style={{ position: 'relative' }}>
      <AnimatePresence mode="popLayout">
        {clips.map((clip, index) => {
          const selected = index === selectedIndex;
          const preview = oneLine(clip.preview);
          const meta = clipMeta(clip, now);
          return (
            <motion.div key={clip.id} {...RESULT_ITEM(index < STAGGER_CAP ? index : 0)}>
              <div
                ref={selected ? selectedRowRef : undefined}
                onClick={() => onChoose(clip)}
                onMouseMove={() => {
                  if (!selected) onHover(index);
                }}
                role="option"
                aria-selected={selected}
                aria-label={meta ? `${preview}, ${meta}` : preview}
                data-selected={selected}
                className="list-row flex flex-col justify-center min-w-0"
              >
                <span className="truncate text-[13px]" style={{ color: 'var(--text)' }}>
                  {preview || 'Empty clip'}
                </span>
                {meta && (
                  <span className="truncate text-xs" style={{ color: 'var(--muted)' }}>
                    {meta}
                  </span>
                )}
              </div>
            </motion.div>
          );
        })}
      </AnimatePresence>
    </div>
  );
};
