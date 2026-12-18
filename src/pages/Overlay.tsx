import React, { useEffect, useMemo, useRef, useState } from 'react';
import { useNavigate } from 'react-router-dom';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { Keyboard, Settings as SettingsIcon } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { PairingDialog } from '../components/PairingDialog';
import { SearchBar } from '../components/SearchBar';
import { ResultList } from '../components/ResultList';
import { DevicePicker } from '../components/DevicePicker';
import { SearchLoadingBar } from '../components/SearchLoadingBar';
import { TransferCard } from '../components/TransferCard';
import { IndexingBanner } from '../components/IndexingBanner';
import { EmptyState } from '../components/EmptyState';
import { CrashPopup, CrashReport } from '../components/CrashPopup';
import { WhatsNewModal, WhatsNewEntry } from '../components/WhatsNewModal';
import { SetupFlow } from '../components/SetupFlow';
import { UpdateNotice } from '../components/UpdateNotice';
import { useUpdateNotice } from '../hooks/useUpdateNotice';
import { PathBreadcrumb } from '../components/PathBreadcrumb';
import { PathResults } from '../components/PathResults';
import { ClipList } from '../components/ClipList';
import { ShortcutGuide } from '../components/ShortcutGuide';
import { TestBuildBadge } from '../components/TestBuildBadge';
import { formatHotkey, isMacPlatform, shortcutGroups } from '../utils/shortcuts';
import { useLatestAnswer } from '../hooks/useLatestAnswer';
import {
  ClipPreview,
  ClipPreviewList,
  DeviceOption,
  IpcStatus,
  PathEntry,
  PathListing,
  Peer,
  SearchResult,
  TrustedPeer,
} from '../types';
import { clipCopyError, clipEmptyMessage, clipListError } from '../utils/clipFormat';
import { useTheme } from '../hooks/useTheme';
import { useEntranceOnShow } from '../hooks/useEntranceOnShow';
import { OVERLAY_ENTER } from '../animations';
import { parseInput } from '../utils/parseInput';
import { stepDown, stepUp } from '../utils/navigation';
import {
  AUTO_SELECT_KEY,
  AutoSelectMode,
  DEFAULT_AUTO_SELECT,
  parseAutoSelect,
  resultKey,
  selectionForResults,
} from '../utils/selection';
import { describeError } from '../utils/errors';
import {
  goUpTarget,
  initialPathSelection,
  isCurrentListing,
  separatorAccept,
  tabCompletion,
} from '../utils/pathKeys';

/** Debounce for path listings: short, since listing a folder is local and fast. */
const PATH_DEBOUNCE_MS = 60;

/** Recent clips for an empty filter, otherwise clips matching the filter. */
function searchClips(query: string): Promise<ClipPreviewList> {
  return invoke<ClipPreviewList>('search_local_clips', { query: query || null }).catch(e => {
    console.error('Failed to read clipboard history:', e);
    throw e;
  });
}

function listPath(input: string): Promise<PathListing> {
  return invoke<PathListing>('list_path_entries', { input }).catch(e => {
    console.error('Failed to list a path:', e);
    throw e;
  });
}

interface IncomingPair {
  device_id: string;
  device_name: string;
  verify_code: string;
}

export const Overlay: React.FC = () => {
  const entrance = useEntranceOnShow(OVERLAY_ENTER);
  const [incomingPair, setIncomingPair] = useState<IncomingPair | null>(null);

  const [inputValue, setInputValue] = useState('');
  const [results, setResults] = useState<SearchResult[]>([]);
  // -1 means nothing is highlighted; the "Select first result" setting may
  // highlight row 0 when results arrive.
  const [selectedIndex, setSelectedIndex] = useState(-1);
  const [autoSelect, setAutoSelect] = useState<AutoSelectMode>(DEFAULT_AUTO_SELECT);
  // Whether the user moved the highlight (keyboard or mouse) since the query
  // last changed, and which row they chose. A user choice is never overridden.
  const [userMoved, setUserMoved] = useState(false);
  const [userKey, setUserKey] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [remoteSearchLoading, setRemoteSearchLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [noIndexedDirs, setNoIndexedDirs] = useState(false);

  const [availableDevices, setAvailableDevices] = useState<DeviceOption[]>([]);
  const [selectedDevice, setSelectedDevice] = useState<DeviceOption | null>(null);
  const [showDevicePicker, setShowDevicePicker] = useState(false);
  const [devicePickerIndex, setDevicePickerIndex] = useState(0);
  const [confirmingTransfer, setConfirmingTransfer] = useState<SearchResult | null>(null);
  const [expandedResultPath, setExpandedResultPath] = useState<string | null>(null);
  const [expandedActionIndex, setExpandedActionIndex] = useState(0);
  const [sendToDevicesPath, setSendToDevicesPath] = useState<string | null>(null);

  const [ipcStatus, setIpcStatus] = useState<IpcStatus | null>(null);
  const [crashReport, setCrashReport] = useState<CrashReport | null>(null);
  // The latest release notes and the running version they are shown for.
  const [whatsNew, setWhatsNew] = useState<{ entry: WhatsNewEntry; version: string } | null>(null);
  const [setupPending, setSetupPending] = useState(false);
  const [guideOpen, setGuideOpen] = useState(false);
  // The global hotkey as the guide shows it, read from settings.
  const [hotkeyLabel, setHotkeyLabel] = useState<string | null>(null);

  const searchInputRef = useRef<HTMLInputElement>(null);
  // Only the newest search may set results, so a slow earlier query that
  // finishes late cannot replace newer results.
  const searchSeqRef = useRef(0);
  // True while the shown results belong to an older query than the input.
  const searchPendingRef = useRef(false);
  // Enter pressed while a local search was pending: run the top result once
  // it arrives, if the auto-select rule picks one.
  const pendingEnterRef = useRef(false);

  const { apply: applyTheme } = useTheme();
  const nav = useNavigate();
  // Lowest priority: never shown over the crash report, What's New or setup.
  const updateNotice = useUpdateNotice(crashReport !== null || whatsNew !== null || setupPending);

  // Subtle SynaptClip presence indicator; refreshed every 30 seconds.
  useEffect(() => {
    const load = () => {
      invoke<IpcStatus>('get_ipc_status').then(setIpcStatus).catch(() => undefined);
    };
    load();
    const id = setInterval(load, 30000);
    return () => clearInterval(id);
  }, []);

  // Offer to report a crash from the previous session, unless crash report
  // prompts are turned off in Settings. A missing setting means on.
  useEffect(() => {
    (async () => {
      const enabled = await invoke<string | null>('get_setting', { key: 'crash_reports_enabled' }).catch(() => null);
      if (enabled === 'false') return;
      const report = await invoke<CrashReport | null>('check_crash_log').catch(() => null);
      if (report) setCrashReport(report);
    })();
  }, []);

  // A fresh install runs the setup flow, shown without waiting for the hotkey
  // the user does not know yet, and has no release notes to announce. Any
  // other launch shows the latest release notes once per version.
  useEffect(() => {
    (async () => {
      try {
        if (await invoke<boolean>('is_first_launch')) {
          setSetupPending(true);
          invoke('show_main_window').catch(e => console.error('Failed to show the window:', e));
          const version = await invoke<string>('get_app_version');
          await invoke('set_last_seen_version', { version });
          return;
        }
        const [versions, lastSeen, current] = await Promise.all([
          invoke<WhatsNewEntry[]>('get_whats_new'),
          invoke<string | null>('get_last_seen_version'),
          invoke<string>('get_app_version'),
        ]);
        const latest = versions[0];
        if (lastSeen !== current && latest) {
          setWhatsNew({ entry: latest, version: current });
        }
      } catch (e) {
        console.error('Failed to run the startup checks:', e);
      }
    })();
  }, []);

  const dismissWhatsNew = () => {
    if (whatsNew) {
      // A failed write only means the notes show again next launch.
      invoke('set_last_seen_version', { version: whatsNew.version }).catch(e =>
        console.error('Failed to record seen release notes:', e),
      );
    }
    setWhatsNew(null);
  };

  const openChangelog = () => {
    invoke('open_changelog').catch(e =>
      setError(describeError(e, 'Could not open the changelog in your browser.')),
    );
  };

  const parsedInput = useMemo(
    () => parseInput(inputValue, selectedDevice !== null),
    [inputValue, selectedDevice],
  );

  const deviceFilter = inputValue.startsWith('@') ? inputValue.slice(1).toLowerCase() : '';
  const filteredDevices = useMemo(
    () => availableDevices.filter(d => d.device_name.toLowerCase().startsWith(deviceFilter)),
    [availableDevices, deviceFilter],
  );

  // On a tagged remote device a leading '/' is still the remote folder search
  // (the remote engine routes '/' queries to a directory-only search). Locally
  // a path shape is terminal-style path search instead.
  const isFolderQuery = selectedDevice !== null && parsedInput.query.startsWith('/');

  // --- Path search ---
  const isPathMode = parsedInput.mode === 'path';
  const pathAnswer = useLatestAnswer<PathListing>(
    isPathMode && !showDevicePicker ? inputValue : null,
    listPath,
    PATH_DEBOUNCE_MS,
  );
  // The newest listing stays on screen while the next one loads, so the list
  // does not flicker; keys act only on the listing for the current input.
  const shownListing = isPathMode ? pathAnswer.data : null;
  const pathEntries = shownListing?.entries ?? [];
  const [pathIndex, setPathIndex] = useState(-1);
  // Whether the user moved the path highlight with the arrow keys since the
  // input last changed. Only then does typing a separator accept a folder.
  const [pathArrowMoved, setPathArrowMoved] = useState(false);
  // Enter pressed before the current input's listing arrived.
  const pendingPathEnterRef = useRef(false);

  // --- Clipboard history (clip:) ---
  // Requested only once the colon is typed; the filter text is the key, so
  // "clip:" and "clip: " share one answer.
  const isClipMode = parsedInput.mode === 'clip';
  const clipQuery = parsedInput.query;
  const clipAnswer = useLatestAnswer<ClipPreviewList>(
    isClipMode && !showDevicePicker ? clipQuery : null,
    searchClips,
    PATH_DEBOUNCE_MS,
  );
  const clipsCurrent = isClipMode && clipAnswer.dataKey === clipQuery && clipAnswer.error === null;
  const shownClips = isClipMode && clipAnswer.error === null ? clipAnswer.data?.clips ?? [] : [];
  const [clipIndex, setClipIndex] = useState(-1);
  const [clipCopyFailure, setClipCopyFailure] = useState<string | null>(null);
  const pendingClipEnterRef = useRef(false);

  // Reconcile the theme against the persisted setting on mount (the theme is
  // changed from Settings; the overlay only applies it).
  useEffect(() => {
    invoke<string | null>('get_setting', { key: 'theme' })
      .then(t => applyTheme(t ?? 'dark'))
      .catch(() => undefined);
    // applyTheme is stable for our purposes; run once on mount.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // Refresh the @ picker's device list. Presence does not need to be real-time
  // here, so a 10s poll is sufficient.
  useEffect(() => {
    const fetchDevices = async () => {
      const trusted = await invoke<TrustedPeer[]>('get_trusted_peers').catch(() => []);
      const peers = await invoke<Peer[]>('get_peers').catch(() => []);
      const online = new Set(peers.map(p => p.device_id));
      setAvailableDevices(
        trusted.map(t => ({
          device_id: t.device_id,
          device_name: t.device_name,
          ip: peers.find(p => p.device_id === t.device_id)?.ip ?? '',
          online: online.has(t.device_id),
        })),
      );
    };
    fetchDevices();
    const id = setInterval(fetchDevices, 10000);
    return () => clearInterval(id);
  }, []);

  // Responder side of pairing: an incoming request raises the pairing dialog.
  // Pairing is initiated from Settings; the overlay only responds.
  useEffect(() => {
    const unlisten = listen<IncomingPair>('pair-request', e => setIncomingPair(e.payload));
    return () => {
      unlisten.then(fn => fn());
    };
  }, []);

  // Surface a prompt when no directories are configured for indexing, so an
  // empty result list is not mistaken for a broken search.
  useEffect(() => {
    interface IndexStatus {
      indexed_dirs_count: number;
    }
    invoke<IndexStatus>('get_index_status')
      .then(s => setNoIndexedDirs(s.indexed_dirs_count === 0))
      .catch(() => undefined);
    const unlisten = listen('no-indexed-dirs', () => setNoIndexedDirs(true));
    return () => {
      unlisten.then(fn => fn());
    };
  }, []);

  // Read on mount; the overlay remounts after Settings, so a changed hotkey shows.
  useEffect(() => {
    invoke<string | null>('get_setting', { key: 'hotkey' })
      .then(v => setHotkeyLabel(v ? formatHotkey(v, isMacPlatform(navigator.userAgent)) : null))
      .catch(() => undefined);
  }, []);

  // Two modals never stack: an incoming pairing request takes over from the guide.
  useEffect(() => {
    if (incomingPair) setGuideOpen(false);
  }, [incomingPair]);

  // The guide opens only when no other dialog is up: setup, What's New and
  // pairing come first.
  const openGuide = () => {
    if (setupPending || whatsNew || incomingPair) return;
    setExpandedResultPath(null);
    setGuideOpen(true);
  };

  const closeGuide = () => {
    setGuideOpen(false);
    searchInputRef.current?.focus();
  };

  // Settings is a separate route, so the overlay remounts after it and this
  // picks up a changed preference.
  useEffect(() => {
    invoke<string | null>('get_setting', { key: AUTO_SELECT_KEY })
      .then(v => setAutoSelect(parseAutoSelect(v)))
      .catch(() => undefined);
  }, []);

  // A new query starts with no user choice and no queued Enter.
  useEffect(() => {
    setUserMoved(false);
    setUserKey(null);
    pendingEnterRef.current = false;
    setPathArrowMoved(false);
    pendingPathEnterRef.current = false;
    pendingClipEnterRef.current = false;
    setClipCopyFailure(null);
  }, [inputValue, selectedDevice]);

  // New clips highlight the newest, so "clip:" then Enter copies it. This is
  // part of clip mode, not the "Select first result" setting.
  useEffect(() => {
    if (!clipsCurrent) return;
    const clips = clipAnswer.data?.clips ?? [];
    const next = clips.length > 0 ? 0 : -1;
    setClipIndex(next);
    if (pendingClipEnterRef.current) {
      pendingClipEnterRef.current = false;
      const clip = clips[next];
      if (clip) copyClip(clip);
    }
    // Runs only when an answer arrives for the current filter.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [clipAnswer.data, clipsCurrent]);

  // A listing for the current input sets the path highlight, then runs a
  // queued Enter against it.
  useEffect(() => {
    const listing = pathAnswer.data;
    if (!isCurrentListing(listing, inputValue)) return;
    const next = initialPathSelection(inputValue, listing);
    setPathIndex(next);
    if (pendingPathEnterRef.current) {
      pendingPathEnterRef.current = false;
      const entry = listing.entries[next];
      if (entry) choosePathEntry(entry);
    }
    // Runs only when a listing arrives; the input is read as of that render.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [pathAnswer.data]);

  // Decide the highlight for each new result set, and run a queued Enter.
  useEffect(() => {
    const next = selectionForResults({
      results,
      mode: autoSelect,
      remote: selectedDevice !== null,
      userMoved,
      userSelectedKey: userKey,
    });
    setSelectedIndex(next);
    if (pendingEnterRef.current) {
      pendingEnterRef.current = false;
      const top = results[next];
      if (top && !selectedDevice) openSelected(top);
    }
    // Runs only when the result set changes; the other values are read as of
    // that render on purpose.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [results]);

  // Open the @ device picker while the input begins with @ and no device is yet
  // selected. The @settings shortcut still routes to Settings, so it is excluded.
  useEffect(() => {
    if (selectedDevice) {
      setShowDevicePicker(false);
      return;
    }
    if (inputValue.startsWith('@') && inputValue.toLowerCase() !== '@settings') {
      setShowDevicePicker(true);
      setDevicePickerIndex(0);
    } else {
      setShowDevicePicker(false);
    }
  }, [inputValue, selectedDevice]);

  useEffect(() => {
    const seq = ++searchSeqRef.current;
    const isCurrent = () => seq === searchSeqRef.current;
    searchPendingRef.current = false;

    // The picker is open: defer searching until a device is chosen.
    if (showDevicePicker) {
      return;
    }

    if (selectedDevice) {
      const query = parsedInput.query;
      if (query.length === 0) {
        setResults([]);
        setError(null);
        return;
      }
      setError(null);
      const handle = setTimeout(() => {
        setRemoteSearchLoading(true);
        invoke<SearchResult[]>('search_remote', { deviceId: selectedDevice.device_id, query })
          .then(r => {
            if (!isCurrent()) return;
            setResults(r);
            setRemoteSearchLoading(false);
          })
          .catch(e => {
            if (!isCurrent()) return;
            setError(describeError(e, `Could not search ${selectedDevice.device_name}. Try again.`));
            setResults([]);
            setRemoteSearchLoading(false);
          });
      }, 150);
      return () => clearTimeout(handle);
    }

    const { mode, query } = parsedInput;
    if (mode === 'settings') {
      nav('/settings');
      return;
    }
    // Path and clipboard modes fetch their own answers.
    if (mode === 'calc' || mode === 'remote' || mode === 'path' || mode === 'clip' || query.length === 0) {
      setResults([]);
      setError(null);
      return;
    }
    setError(null);
    searchPendingRef.current = true;
    const handle = setTimeout(async () => {
      setLoading(true);
      try {
        const r = await invoke<SearchResult[]>('search_local', { query });
        if (!isCurrent()) return;
        searchPendingRef.current = false;
        setResults(r);
      } catch (e) {
        if (!isCurrent()) return;
        searchPendingRef.current = false;
        pendingEnterRef.current = false;
        setError(describeError(e, 'Search failed. Try again, or rescan your folders in Settings.'));
        setResults([]);
      } finally {
        setLoading(false);
      }
    }, 150);
    return () => clearTimeout(handle);
  }, [parsedInput, selectedDevice, showDevicePicker, nav]);

  // Hide only once the action has succeeded, so a failure stays on screen
  // with an explanation instead of the overlay silently disappearing.
  const runThenHide = (action: Promise<unknown>, failure: string) => {
    action
      .then(() => invoke('hide_window'))
      .catch(e => setError(describeError(e, failure)));
  };

  const openSelected = (result: SearchResult) => {
    if (result.result_type === 'App') {
      runThenHide(invoke('launch_app', { exec: result.exec }), `Could not open ${result.name}.`);
    } else {
      runThenHide(invoke('open_file_path', { path: result.path }), `Could not open ${result.name}.`);
    }
  };

  // Enter on a folder lists it; Enter on a file opens it like a search result.
  const choosePathEntry = (entry: PathEntry) => {
    if (entry.is_dir) {
      setInputValue(entry.completion);
      searchInputRef.current?.focus();
    } else {
      runThenHide(invoke('open_file_path', { path: entry.path }), `Could not open ${entry.name}.`);
    }
  };

  // Copy through SynaptClip, then hide like launching an app. A failure stays
  // on screen with the reason.
  const copyClip = (clip: ClipPreview) => {
    setClipCopyFailure(null);
    invoke('copy_local_clip', { id: clip.id })
      .then(() => invoke('hide_window'))
      .catch(e => {
        console.error('Failed to copy a clip:', e);
        setClipCopyFailure(clipCopyError(e));
      });
  };

  const navigatePath = (input: string) => {
    setInputValue(input);
    searchInputRef.current?.focus();
  };

  // Tab completes, Backspace on an empty name goes up a folder, and a typed
  // separator accepts a folder the user arrowed to. Anything else edits text.
  const handleModeKey = (key: string, caretAtEnd: boolean, shiftKey: boolean): boolean => {
    // "?" is the typed character, so it works on any keyboard layout. With
    // text in the input it types normally.
    if (key === '?' && inputValue === '' && !confirmingTransfer && sendToDevicesPath === null) {
      openGuide();
      return true;
    }
    if (!isPathMode) return false;
    let next: string | null = null;
    if (key === 'Tab' && !shiftKey) {
      next = tabCompletion(inputValue, pathAnswer.data, pathIndex);
    } else if (key === 'Backspace' && caretAtEnd) {
      next = goUpTarget(inputValue, pathAnswer.data);
    } else if ((key === '/' || key === '\\') && caretAtEnd) {
      next = separatorAccept(key, inputValue, pathAnswer.data, pathIndex, pathArrowMoved);
    }
    if (next === null) return false;
    setInputValue(next);
    return true;
  };

  // Keyboard navigation is driven from the search input (which retains focus
  // throughout) so the user can keep refining the query while browsing results.
  // Any keyboard or mouse move is the user's choice and is kept when results
  // update. Moving up from the top row clears the highlight, and it stays
  // clear until the query changes, so Enter then does nothing.
  const moveSelection = (next: number) => {
    const target = next >= 0 ? results[next] : undefined;
    setUserMoved(true);
    setUserKey(target ? resultKey(target) : null);
    setSelectedIndex(target ? next : -1);
  };

  const handleArrowDown = () => {
    if (isClipMode) {
      setClipIndex(i => stepDown(i, shownClips.length));
      return;
    }
    if (isPathMode) {
      setPathArrowMoved(true);
      setPathIndex(stepDown(pathIndex, pathEntries.length));
      return;
    }
    moveSelection(stepDown(selectedIndex, results.length));
  };

  const handleArrowUp = () => {
    if (isClipMode) {
      setClipIndex(i => stepUp(i));
    } else if (isPathMode) {
      setPathArrowMoved(true);
      setPathIndex(stepUp(pathIndex));
    } else {
      moveSelection(stepUp(selectedIndex));
    }
    searchInputRef.current?.focus();
  };

  const handleEnter = () => {
    if (isClipMode) {
      if (!clipsCurrent) {
        if (clipAnswer.error === null) pendingClipEnterRef.current = true;
        return;
      }
      const clip = shownClips[clipIndex];
      if (clip) copyClip(clip);
      return;
    }
    if (isPathMode) {
      const listing = pathAnswer.data;
      if (!isCurrentListing(listing, inputValue)) {
        // Wait for this input's listing, unless its request already failed.
        if (pathAnswer.error === null) pendingPathEnterRef.current = true;
        return;
      }
      const entry = listing.entries[pathIndex];
      if (entry) choosePathEntry(entry);
      return;
    }
    // The shown results are from an older query: wait for the current one
    // rather than open a row the user may not mean.
    if (searchPendingRef.current && !userMoved && !selectedDevice && autoSelect !== 'off') {
      pendingEnterRef.current = true;
      return;
    }
    const result = results[selectedIndex];
    if (selectedIndex < 0 || !result) return;
    // Remote directory results (folder search) have no transfer/launch action;
    // a directory cannot be downloaded as a file, so do nothing on Enter.
    if (selectedDevice && isFolderQuery && result.result_type === 'File') {
      return;
    }
    // Other remote results require an explicit confirmation: a download for
    // files, a launch for apps, rather than acting on a non-local path directly.
    if (selectedDevice && (result.result_type === 'File' || result.result_type === 'App')) {
      setConfirmingTransfer(result);
      return;
    }
    openSelected(result);
  };

  const confirmTransfer = () => {
    const result = confirmingTransfer;
    setConfirmingTransfer(null);
    searchInputRef.current?.focus();
    if (!result || !selectedDevice) return;
    if (result.result_type === 'App') {
      invoke('remote_launch_app', {
        deviceId: selectedDevice.device_id,
        appSourcePath: result.path,
      }).catch(e =>
        setError(describeError(e, `Could not open ${result.name} on ${selectedDevice.device_name}.`)),
      );
    } else {
      invoke('request_file_cmd', {
        deviceId: selectedDevice.device_id,
        remotePath: result.path,
      }).catch(e =>
        setError(describeError(e, `Could not download ${result.name} from ${selectedDevice.device_name}.`)),
      );
    }
  };

  const cancelTransfer = () => {
    setConfirmingTransfer(null);
    searchInputRef.current?.focus();
  };

  // Right-arrow file action expansion (local files only). Folders in path
  // search have none: Enter lists them.
  const expandActions = () => {
    if (isPathMode) {
      const entry = pathEntries[pathIndex];
      if (entry && !entry.is_dir && !shownListing?.ambiguous) {
        setExpandedResultPath(entry.path);
        setExpandedActionIndex(0);
      }
      return;
    }
    const result = results[selectedIndex];
    if (selectedIndex >= 0 && result && result.result_type === 'File' && !selectedDevice) {
      setExpandedResultPath(result.path);
      setExpandedActionIndex(0);
    }
  };

  const executeExpandedAction = (path: string, actionIndex: number) => {
    if (actionIndex === 0) {
      runThenHide(invoke('open_file_path', { path }), 'Could not open the file.');
      setExpandedResultPath(null);
    } else if (actionIndex === 1) {
      runThenHide(invoke('reveal_in_files', { path }), 'Could not show the file in your file manager.');
      setExpandedResultPath(null);
    } else {
      setExpandedResultPath(null);
      setSendToDevicesPath(path);
    }
  };

  const closeSendToDevices = () => {
    setSendToDevicesPath(null);
    searchInputRef.current?.focus();
  };

  // Collapse the action expansion when the query or the highlighted row changes.
  useEffect(() => {
    setExpandedResultPath(null);
    setSendToDevicesPath(null);
  }, [inputValue]);

  useEffect(() => {
    setExpandedResultPath(null);
  }, [selectedIndex, pathIndex]);

  const selectDevice = (device: DeviceOption) => {
    setSelectedDevice(device);
    setShowDevicePicker(false);
    setInputValue('');
    setResults([]);
    searchInputRef.current?.focus();
  };

  const clearDevice = (reopenPicker: boolean) => {
    setSelectedDevice(null);
    setResults([]);
    setError(null);
    setInputValue(reopenPicker ? '@' : '');
    searchInputRef.current?.focus();
  };

  const handlePickerArrowDown = () => {
    setDevicePickerIndex(i => Math.min(i + 1, filteredDevices.length - 1));
  };

  const handlePickerArrowUp = () => {
    setDevicePickerIndex(i => Math.max(i - 1, 0));
  };

  const handlePickerSelect = () => {
    const device = filteredDevices[devicePickerIndex];
    if (device) selectDevice(device);
  };

  const handlePickerClose = () => {
    setShowDevicePicker(false);
    setInputValue('');
  };

  // Escape that a picker, action menu or confirmation already handled stops
  // there; only an unhandled Escape hides the overlay.
  const handleRootKeyDown = (e: React.KeyboardEvent<HTMLDivElement>) => {
    if (e.key === 'Escape' && !e.defaultPrevented) {
      e.preventDefault();
      invoke('hide_window').catch(() => {});
    }
  };

  const hasQuery = parsedInput.query.length > 0;
  const currentResult = selectedIndex >= 0 ? results[selectedIndex] : undefined;
  const currentEntry = isPathMode && pathIndex >= 0 ? pathEntries[pathIndex] : undefined;
  const canExpand =
    (isPathMode
      ? !!currentEntry && !currentEntry.is_dir && !shownListing?.ambiguous
      : !!currentResult && currentResult.result_type === 'File' && !selectedDevice) &&
    expandedResultPath === null &&
    sendToDevicesPath === null;

  return (
    <motion.div
      initial={OVERLAY_ENTER.initial}
      animate={entrance}
      tabIndex={0}
      onKeyDown={handleRootKeyDown}
      className="flex flex-col w-screen h-screen overflow-hidden focus:outline-none relative"
      style={{
        backgroundColor: 'var(--bg)',
        color: 'var(--text)',
        borderRadius: '8px',
      }}
    >
      <div
        className="flex items-center justify-between px-3 shrink-0"
        style={{ height: '40px', backgroundColor: 'var(--bg)' }}
      >
        <div className="flex items-center gap-2">
          <img
            src="/assets/images/logo/png/SynaptV2_White_PNG.png"
            alt="Synapt"
            className="h-4 w-4"
          />
          <span className="text-xs font-medium">Synapt</span>
          {ipcStatus?.synaptclip_present && (
            <span className="text-xs" style={{ color: 'var(--muted)' }}>
              | SynaptClip connected
            </span>
          )}
        </div>
        <div className="flex items-center gap-1 min-w-0">
          <TestBuildBadge />
          <button
            type="button"
            onClick={openGuide}
            title="Keyboard shortcuts (?)"
            aria-label="Keyboard shortcuts"
            aria-haspopup="dialog"
            className="icon-button"
          >
            <Keyboard size={14} />
          </button>
          <button
            type="button"
            onClick={() => nav('/settings')}
            title="Settings"
            aria-label="Settings"
            className="icon-button"
          >
            <SettingsIcon size={14} />
          </button>
        </div>
      </div>

      <div className="relative shrink-0">
        <SearchBar
          value={inputValue}
          onValueChange={setInputValue}
          inputRef={searchInputRef}
          selectedDevice={selectedDevice}
          onClearDevice={clearDevice}
          showDevicePicker={showDevicePicker}
          canExpand={canExpand}
          expandNeedsCaretAtEnd={isPathMode ? !pathArrowMoved : !userMoved}
          expanded={expandedResultPath !== null}
          onArrowDown={handleArrowDown}
          onArrowUp={handleArrowUp}
          onArrowRight={expandActions}
          onEnter={handleEnter}
          onEscape={() => invoke('hide_window').catch(() => {})}
          onPickerArrowDown={handlePickerArrowDown}
          onPickerArrowUp={handlePickerArrowUp}
          onPickerSelect={handlePickerSelect}
          onPickerClose={handlePickerClose}
          onExpandArrowDown={() => setExpandedActionIndex(i => (i + 1) % 3)}
          onExpandArrowUp={() => setExpandedActionIndex(i => (i + 2) % 3)}
          onExpandEnter={() => {
            if (expandedResultPath) executeExpandedAction(expandedResultPath, expandedActionIndex);
          }}
          onExpandCollapse={() => setExpandedResultPath(null)}
          onModeKey={handleModeKey}
        />
        {showDevicePicker && (
          <DevicePicker
            devices={filteredDevices}
            selectedIndex={devicePickerIndex}
            onSelect={selectDevice}
            onClose={handlePickerClose}
          />
        )}
      </div>

      {isPathMode && shownListing && (
        <PathBreadcrumb
          crumbs={shownListing.breadcrumb}
          onNavigate={navigatePath}
          onEscape={() => searchInputRef.current?.focus()}
        />
      )}

      <SearchLoadingBar visible={remoteSearchLoading || pathAnswer.slow || clipAnswer.slow} />
      <TransferCard />

      {/* Only on the idle screen, so it never competes with results. */}
      <AnimatePresence>
        {updateNotice.visible && updateNotice.info && inputValue.length === 0 && !selectedDevice && !showDevicePicker && (
          <UpdateNotice
            key="update-notice"
            appName="Synapt"
            version={updateNotice.info.version}
            installing={updateNotice.installing}
            error={updateNotice.error}
            onInstall={updateNotice.install}
            onDismiss={updateNotice.dismiss}
            margin="0 12px 8px"
          />
        )}
      </AnimatePresence>

      <div className="flex-1 overflow-y-auto">
        {error && (
          <p role="alert" className="error-text px-4 py-2">
            {error}
          </p>
        )}
        {loading && (
          <p className="text-sm text-center py-6" style={{ color: 'var(--muted)' }}>
            Searching...
          </p>
        )}
        {isPathMode && (
          <PathResults
            listing={shownListing}
            failed={pathAnswer.error !== null}
            selectedIndex={pathIndex}
            onChoose={choosePathEntry}
            onHover={setPathIndex}
            onNavigate={navigatePath}
            expandedPath={expandedResultPath}
            expandedActionIndex={expandedActionIndex}
            onActionHover={setExpandedActionIndex}
            onActionExecute={executeExpandedAction}
            sendToDevicesPath={sendToDevicesPath}
            devices={availableDevices}
            onCloseSendToDevices={closeSendToDevices}
          />
        )}
        {isClipMode && clipCopyFailure && (
          <p role="alert" className="error-text px-4 py-2">
            {clipCopyFailure}
          </p>
        )}
        {isClipMode && clipAnswer.error !== null && (
          <EmptyState {...clipListError(clipAnswer.error)} />
        )}
        {isClipMode && clipsCurrent && shownClips.length === 0 && (
          <EmptyState {...clipEmptyMessage(clipQuery)} />
        )}
        {isClipMode && shownClips.length > 0 && (
          <ClipList
            clips={shownClips}
            selectedIndex={clipIndex}
            onChoose={copyClip}
            onHover={setClipIndex}
          />
        )}
        {!loading &&
          !remoteSearchLoading &&
          !error &&
          results.length === 0 &&
          hasQuery &&
          parsedInput.mode !== 'calc' &&
          parsedInput.mode !== 'path' &&
          parsedInput.mode !== 'clip' && (
          selectedDevice ? (
            <EmptyState
              title={`No shared results from ${selectedDevice.device_name}`}
              detail={
                <>
                  Remote search only covers that device&rsquo;s shared folders. Add a shared
                  folder in Settings on {selectedDevice.device_name}, or wait for it to finish
                  indexing.
                </>
              }
            />
          ) : noIndexedDirs ? (
            <EmptyState
              title="Nothing is indexed yet"
              detail="Choose the folders Synapt should search."
              action={
                <button type="button" onClick={() => nav('/settings')} className="btn btn-primary">
                  Open Settings
                </button>
              }
            />
          ) : (
            <EmptyState
              title={`No results for \u201c${parsedInput.query}\u201d`}
              detail="Check the spelling, or add more folders to the index in Settings."
            />
          )
        )}
        {!hasQuery &&
          parsedInput.mode !== 'clip' &&
          !showDevicePicker &&
          !loading &&
          !remoteSearchLoading &&
          !error &&
          results.length === 0 && (
            <EmptyState
              title="Try searching"
              detail={
                <div className="flex flex-col gap-1">
                  <p>Type to search files and apps</p>
                  <p>/ or ~ to browse folders</p>
                  <p>@ to search a paired device</p>
                  <p>clip: to search your clipboard history</p>
                  <p>Right arrow on a file for actions</p>
                  <p>Type a calculation like 45 * 12</p>
                </div>
              }
            />
          )}
        {results.length > 0 && (
          <ResultList
            results={results}
            selectedIndex={selectedIndex}
            onSelect={openSelected}
            onHover={moveSelection}
            confirmingPath={confirmingTransfer?.path ?? null}
            confirmMessage={
              confirmingTransfer && selectedDevice
                ? confirmingTransfer.result_type === 'App'
                  ? `Launch ${confirmingTransfer.name} on ${selectedDevice.device_name}?`
                  : `Download ${confirmingTransfer.name} from ${selectedDevice.device_name}?`
                : ''
            }
            confirmLabel={confirmingTransfer?.result_type === 'App' ? 'Launch' : 'Download'}
            onConfirmTransfer={confirmTransfer}
            onCancelTransfer={cancelTransfer}
            expandedPath={expandedResultPath}
            expandedActionIndex={expandedActionIndex}
            onActionHover={setExpandedActionIndex}
            onActionExecute={executeExpandedAction}
            sendToDevicesPath={sendToDevicesPath}
            devices={availableDevices}
            onCloseSendToDevices={closeSendToDevices}
            resultsAreFolders={isFolderQuery}
          />
        )}
      </div>

      {incomingPair && (
        <PairingDialog
          mode="responder"
          incomingPair={incomingPair}
          onClose={() => setIncomingPair(null)}
        />
      )}

      <AnimatePresence>
        {crashReport && (
          <CrashPopup
            key="crash-popup"
            report={crashReport}
            onSend={() => setCrashReport(null)}
            onDismiss={() => setCrashReport(null)}
          />
        )}
      </AnimatePresence>

      <IndexingBanner />

      {setupPending && (
        <SetupFlow
          onDone={() => {
            setSetupPending(false);
            searchInputRef.current?.focus();
          }}
        />
      )}

      <AnimatePresence>
        {guideOpen && (
          <ShortcutGuide key="shortcut-guide" groups={shortcutGroups(hotkeyLabel)} onClose={closeGuide} />
        )}
      </AnimatePresence>

      <AnimatePresence>
        {whatsNew && (
          <WhatsNewModal
            key="whats-new"
            title="Synapt was updated"
            data={whatsNew.entry}
            onDismiss={dismissWhatsNew}
            onSeeAll={openChangelog}
          />
        )}
      </AnimatePresence>
    </motion.div>
  );
};
