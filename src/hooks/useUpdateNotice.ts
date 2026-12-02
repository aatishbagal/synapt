import { useCallback, useEffect, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { getCurrentWindow } from '@tauri-apps/api/window';
import {
  UPDATE_NOTICE_DISMISSED_KEY,
  UpdateInfo,
  UpdateStatus,
  shouldShowUpdateNotice,
  updateInstallError,
} from '../utils/updates';

/** Command that returns every stored setting as a key-value map. */
const ALL_SETTINGS_COMMAND = 'get_all_settings';

/**
 * State for the home screen update notice. Reads the cached check when the
 * window opens and listens for update-available, so a found update appears
 * without a restart. Never triggers a network check itself.
 *
 * `suppressed` hides the notice while something with higher priority is on
 * screen (crash report, What's New, onboarding).
 */
export function useUpdateNotice(suppressed: boolean) {
  const [found, setFound] = useState<UpdateInfo | null>(null);
  // Undefined until loaded, so a dismissed version never flashes up.
  const [dismissed, setDismissed] = useState<string | null | undefined>(undefined);
  const [installing, setInstalling] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let active = true;
    const refresh = () => {
      invoke<UpdateStatus>('get_update_status')
        .then(status => {
          if (active) setFound(status.found);
        })
        .catch(e => console.error('Failed to read the update status:', e));
    };
    const unlisten = listen<UpdateInfo>('update-available', event => {
      if (active) setFound(event.payload);
    });
    // Register first, then read the cache, so a check landing in between is not lost.
    unlisten.then(refresh).catch(refresh);
    // The window is hidden and shown rather than remounted, so re-read on show.
    const unlistenFocus = getCurrentWindow().onFocusChanged(({ payload: focused }) => {
      if (focused) refresh();
    });
    invoke<Record<string, string>>(ALL_SETTINGS_COMMAND)
      .then(settings => {
        if (active) setDismissed(settings[UPDATE_NOTICE_DISMISSED_KEY] ?? null);
      })
      .catch(() => {
        if (active) setDismissed(null);
      });
    return () => {
      active = false;
      unlisten.then(stop => stop()).catch(() => undefined);
      unlistenFocus.then(stop => stop()).catch(() => undefined);
    };
  }, []);

  const dismiss = useCallback(() => {
    if (!found) return;
    setDismissed(found.version);
    setError(null);
    // A failed write only means the notice shows again next launch.
    invoke('set_setting', { key: UPDATE_NOTICE_DISMISSED_KEY, value: found.version }).catch(e =>
      console.error('Failed to remember the dismissed update:', e),
    );
  }, [found]);

  const install = useCallback(async () => {
    setInstalling(true);
    setError(null);
    try {
      // Succeeds by restarting into the new version, so nothing follows it.
      await invoke('install_update');
    } catch (e) {
      setError(updateInstallError(e));
    } finally {
      setInstalling(false);
    }
  }, []);

  const visible =
    !suppressed && dismissed !== undefined && shouldShowUpdateNotice(found?.version ?? null, dismissed);

  return { info: found, visible, installing, error, dismiss, install };
}
