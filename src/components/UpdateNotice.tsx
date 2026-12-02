import React from 'react';
import { motion } from 'motion/react';
import { FADE_IN } from '../animations';

interface Props {
  appName: string;
  version: string;
  installing: boolean;
  error: string | null;
  onInstall: () => void;
  onDismiss: () => void;
  /** Outer spacing, so each screen can place the card in its own layout. */
  margin: string;
}

/**
 * Home screen notice for an available update: a plain surface with one line
 * of text and two buttons. Render inside AnimatePresence for the exit fade.
 */
export const UpdateNotice: React.FC<Props> = ({ appName, version, installing, error, onInstall, onDismiss, margin }) => (
  <motion.div
    key="update-notice"
    initial={{ ...FADE_IN.initial, y: 8 }}
    animate={{ ...FADE_IN.animate, y: 0 }}
    exit={{ opacity: 0, y: 8 }}
    transition={FADE_IN.transition}
    className="shrink-0"
    aria-live="polite"
    style={{
      backgroundColor: 'var(--surface)',
      border: '1px solid var(--border)',
      borderRadius: '8px',
      padding: '12px 16px',
      margin,
    }}
  >
    <div className="flex items-center justify-between gap-3">
      <p className="truncate" style={{ color: 'var(--text)', fontSize: '13px', minWidth: 0 }}>
        {appName} {version} is available
      </p>
      <div className="flex items-center gap-2 shrink-0">
        <button type="button" onClick={onDismiss} disabled={installing} className="btn btn-secondary">
          Dismiss
        </button>
        <button type="button" onClick={onInstall} disabled={installing} className="btn btn-primary">
          {installing ? 'Installing...' : 'Install'}
        </button>
      </div>
    </div>
    {installing && (
      <p role="status" className="text-xs mt-2" style={{ color: 'var(--muted)' }}>
        Downloading the update. {appName} will restart when it finishes.
      </p>
    )}
    {error && !installing && (
      <p role="alert" className="error-text mt-2">
        {error}
      </p>
    )}
  </motion.div>
);
