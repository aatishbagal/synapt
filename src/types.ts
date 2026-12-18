export type PeerStatus = 'Discovered' | 'Pairing' | 'Trusted';

export interface Peer {
  device_id: string;
  device_name: string;
  ip: string;
  pairing_port: number;
  status: PeerStatus;
}

export interface TrustedPeer {
  device_id: string;
  device_name: string;
  pubkey_b64: string;
  fingerprint: string;
  paired_at: number;
  last_seen: number | null;
}

/** A trusted device offered in the @ device picker, with live online status. */
export interface DeviceOption {
  device_id: string;
  device_name: string;
  ip: string;
  online: boolean;
}

export interface TransferProgress {
  filename: string;
  bytes_received: number;
  total: number;
}

export interface QueueEntry {
  transfer_id: string;
  filename: string;
  remote_path: string;
  peer_name: string;
  status: 'Queued' | 'InProgress' | 'Complete' | { Failed: { reason: string } } | 'Partial';
  bytes_received: number;
  total: number;
  started_at: number;
}

export type IndexPhase =
  | { type: 'Starting' }
  | { type: 'Scanning' }
  | { type: 'BuildingIndex' }
  | { type: 'Complete'; total_files: number }
  | { type: 'Failed'; reason: string };

export interface IndexProgress {
  phase: IndexPhase;
  files_scanned: number;
  current_dir: string;
  total_dirs: number;
  dirs_done: number;
}

export type InputMode = 'local' | 'path' | 'clip' | 'remote' | 'settings' | 'calc';

export interface ParsedInput {
  raw: string;
  mode: InputMode;
  query: string;
  deviceName: string | null;
}

export type ResultSource = 'LocalFile' | 'LocalApp' | { Remote: { device_name: string } };

export type ResultType = 'File' | 'App';

export interface SearchResult {
  name: string;
  path: string;
  exec: string | null;
  result_type: ResultType;
  source: ResultSource;
  score: number;
  icon_path: string | null;
}

export interface IpcStatus {
  api_active: boolean;
  synaptclip_present: boolean;
  peer_count: number;
}

/// Invite code for manual pairing, plus the address it encodes.
export interface InviteCodeInfo {
  code:         string;
  local_ip:     string;
  pairing_port: number;
}

// --- Path search (`list_path_entries`), mirrored from search/path_list.rs ---

/** Why a path listing could not be produced. */
export type PathErrorKind = 'not_found' | 'not_a_directory' | 'permission_denied' | 'other';

/** One step of the breadcrumb above a path listing. */
export interface PathCrumb {
  name: string;
  path: string;
  /** What the input becomes to list this folder; ends in a separator. */
  completion: string;
}

/** One row of a path listing. */
export interface PathEntry {
  name: string;
  path: string;
  is_dir: boolean;
  is_hidden: boolean;
  /** What the input becomes when this row is chosen; folders end in a separator. */
  completion: string;
}

/** The answer to one `list_path_entries` call. */
export interface PathListing {
  /** The input exactly as sent, so stale answers can be dropped. */
  input: string;
  /** The listed folder; with an error, the deepest folder that did resolve. */
  resolved_dir: string | null;
  parent: string | null;
  /** What the input becomes to list the parent; ends in a separator. */
  parent_completion: string | null;
  breadcrumb: PathCrumb[];
  entries: PathEntry[];
  total: number;
  truncated: boolean;
  exact: boolean;
  ambiguous: boolean;
  error: PathErrorKind | null;
  /** The typed segment that could not be resolved. */
  failed_segment: string | null;
}

// --- SynaptClip history (`search_local_clips`), mirrored from ipc/clip_client.rs ---

export interface ClipPreview {
  id: number;
  /** One line, whitespace collapsed, at most 160 characters. */
  preview: string;
  /** Length of the full clip in characters. */
  length: number;
  /** RFC 3339 timestamp. */
  created_at: string;
  source_label: string | null;
  pinned: boolean;
  content_truncated: boolean;
}

export interface ClipPreviewList {
  clips: ClipPreview[];
  truncated: boolean;
}

export type ClipAccessKind = 'not_running' | 'unsupported' | 'other';

/** The rejection value of `search_local_clips` and `copy_local_clip`. */
export interface ClipAccessError {
  kind: ClipAccessKind;
  message: string;
}

// --- Settings (`get_clipboard_sharing`, `get_window_placement_support`) ---

export interface ClipboardDeviceGrant {
  device_id: string;
  device_name: string;
  granted: boolean;
  granted_at: number | null;
}

export interface ClipboardSharing {
  share_all: boolean;
  devices: ClipboardDeviceGrant[];
}

export interface PlacementSupport {
  supported: boolean;
  reason: string | null;
}

/** Test build details from `get_build_label`. Mirrors `build_info::BuildLabel`. */
export interface BuildLabel {
  /** Test build name such as "0.7.0-beta.1", or null for a regular build. */
  label: string | null;
  /** Short hash of the commit the build was made from. */
  commit: string | null;
  /** True when the working tree had uncommitted changes at build time. */
  dirty: boolean;
}
