import React, { useCallback, useEffect, useRef } from 'react';
import { X } from 'lucide-react';
import { motion, useIsPresent, useReducedMotion } from 'motion/react';
import { FADE_IN, SPRING } from '../animations';
import { ShortcutGroup } from '../utils/shortcuts';

interface Props {
  groups: ShortcutGroup[];
  onClose: () => void;
}

const FOCUSABLE = 'button, [href], input, select, textarea, [tabindex]:not([tabindex="-1"])';

/**
 * Keyboard shortcuts over a dimmed window, built like the What's New modal.
 * Escape, the close button and a click on the backdrop close it. Focus stays
 * inside while it is open; the parent returns it to the search input. The
 * parent wraps it in AnimatePresence for the exit.
 */
export const ShortcutGuide: React.FC<Props> = ({ groups, onClose }) => {
  const reduceMotion = useReducedMotion();
  const isPresent = useIsPresent();
  const cardRef = useRef<HTMLDivElement>(null);
  const closeRef = useRef<HTMLButtonElement>(null);

  const close = useCallback(() => {
    if (isPresent) onClose();
  }, [isPresent, onClose]);

  useEffect(() => {
    closeRef.current?.focus();
  }, []);

  // Captured so Escape closes only the guide, never the window behind it, and
  // Tab cycles inside the card.
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        close();
        return;
      }
      if (e.key !== 'Tab' || !cardRef.current) return;
      const focusable = Array.from(cardRef.current.querySelectorAll<HTMLElement>(FOCUSABLE));
      if (focusable.length === 0) return;
      const first = focusable[0];
      const last = focusable[focusable.length - 1];
      const active = document.activeElement;
      const inside = active instanceof Node && cardRef.current.contains(active);
      if (e.shiftKey && (active === first || !inside)) {
        e.preventDefault();
        last.focus();
      } else if (!e.shiftKey && (active === last || !inside)) {
        e.preventDefault();
        first.focus();
      }
    };
    document.addEventListener('keydown', onKeyDown, true);
    return () => document.removeEventListener('keydown', onKeyDown, true);
  }, [close]);

  const cardHidden = reduceMotion ? { opacity: 0 } : { opacity: 0, scale: 0.95 };

  return (
    <motion.div
      role="dialog"
      aria-modal="true"
      aria-labelledby="shortcut-guide-title"
      initial={{ opacity: 0 }}
      animate={{ opacity: 1 }}
      exit={{ opacity: 0 }}
      transition={FADE_IN.transition}
      onMouseDown={e => {
        if (e.target === e.currentTarget) close();
      }}
      className="fixed inset-0 flex items-center justify-center"
      style={{ zIndex: 2000, backgroundColor: 'var(--backdrop)' }}
    >
      <motion.div
        ref={cardRef}
        initial={cardHidden}
        animate={{ opacity: 1, scale: 1 }}
        exit={cardHidden}
        transition={SPRING}
        className="flex flex-col"
        style={{
          width: 480,
          maxWidth: '90vw',
          maxHeight: 'calc(100vh - 48px)',
          backgroundColor: 'var(--surface)',
          border: '1px solid var(--border)',
          borderRadius: 8,
        }}
      >
        <div className="flex items-center justify-between gap-2 shrink-0" style={{ padding: '16px 24px 8px' }}>
          <h2 id="shortcut-guide-title" className="text-sm font-medium" style={{ color: 'var(--text)' }}>
            Keyboard shortcuts
          </h2>
          <button
            ref={closeRef}
            type="button"
            aria-label="Close"
            title="Close (Esc)"
            onClick={close}
            className="icon-button"
          >
            <X size={14} />
          </button>
        </div>

        {/* The list scrolls on its own and is focusable, so it can be scrolled by keyboard. */}
        <div
          tabIndex={0}
          aria-label="Shortcut list"
          className="overflow-y-auto flex flex-col gap-4"
          style={{ padding: '8px 24px 24px' }}
        >
          {groups.map(group => (
            <section key={group.title} aria-labelledby={`shortcuts-${group.title}`}>
              <h3 id={`shortcuts-${group.title}`} className="section-heading">
                {group.title}
              </h3>
              <dl className="flex flex-col gap-2">
                {group.shortcuts.map(shortcut => (
                  <div key={`${shortcut.keys}:${shortcut.description}`} className="flex items-baseline justify-between gap-4">
                    <dt className="text-xs" style={{ color: 'var(--text)' }}>
                      {shortcut.description}
                    </dt>
                    <dd className="text-xs shrink-0" style={{ color: 'var(--muted)', fontFamily: 'monospace' }}>
                      {shortcut.keys}
                    </dd>
                  </div>
                ))}
              </dl>
            </section>
          ))}
        </div>
      </motion.div>
    </motion.div>
  );
};
