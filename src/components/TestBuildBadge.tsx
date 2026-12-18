import React, { useEffect, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { BuildLabel } from '../types';

/** Human-readable test build text, e.g. "Test build 0.7.0-beta.1 (774098a, uncommitted)". */
function badgeText(build: BuildLabel & { label: string }): string {
  if (!build.commit) return `Test build ${build.label}`;
  return `Test build ${build.label} (${build.commit}${build.dirty ? ', uncommitted' : ''})`;
}

/**
 * Marks a test build in the top bar. Renders nothing on a regular build, so a
 * stable release looks exactly as before.
 */
export const TestBuildBadge: React.FC = () => {
  const [build, setBuild] = useState<BuildLabel | null>(null);
  useEffect(() => {
    invoke<BuildLabel>('get_build_label').then(setBuild).catch(() => setBuild(null));
  }, []);
  if (!build?.label) return null;
  const text = badgeText({ ...build, label: build.label });
  return (
    <span
      className="text-[11px] leading-none px-1.5 py-1 rounded truncate min-w-0 whitespace-nowrap"
      style={{ color: 'var(--danger)', border: '1px dotted var(--danger)' }}
      title={build.dirty ? `${text}: built with uncommitted changes` : text}
    >
      {text}
    </span>
  );
};
