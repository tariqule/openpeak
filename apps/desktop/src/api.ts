import { invoke, isTauri } from '@tauri-apps/api/core';

export type Workspace = { id: string; name: string; protection: 'keychain' | 'passphrase' };
export type Status = { version: string; workspace: Workspace | null; workspaces: Workspace[] };
export type Hit = {
  id: number;
  title: string;
  provider: string;
  project_id: number | null;
  project: string | null;
  category: string | null;
  cwd: string | null;
  branch: string | null;
  started_at: string | null;
  last_at: string | null;
  pinned: boolean;
  archived: boolean;
  subagent: boolean;
  matches: number;
  event_id: number | null;
  snippet: string | null;
  ridge: number[];
};
export type Page = { hits: Hit[]; next: number | null; exact: boolean; semantic?: boolean };
export type Event = { id: number; role: string; kind: string; tool: string | null; text: string; at: string | null };
export type Conversation = {
  id: number;
  provider: string;
  external_id: string;
  title: string;
  original_title: string | null;
  unfinished: string | null;
  cwd: string | null;
  branch: string | null;
  revision: string | null;
  tool_version: string | null;
  url: string | null;
  started_at: string | null;
  last_at: string | null;
  project_id: number | null;
  project: string | null;
  category: string | null;
  summary: string | null;
  pinned: boolean;
  archived: boolean;
  source_path: string | null;
  source_missing: boolean;
  tags: string[];
  paths: { path: string; repo: string | null }[];
  subagents: { id: number; title: string | null }[];
  related: { id: number; title: string; provider: string; last_at: string | null; shared: number }[];
  events: Event[];
  next: number | null;
};
export type Project = {
  id: number;
  name: string;
  path: string | null;
  remote: string | null;
  is_repo: number;
  conversations: number;
  last_at: string | null;
  providers: string[];
};
export type Agent = {
  name: string;
  provider: string | null;
  program: string | null;
  history: string | null;
  can_import: boolean;
  can_resume: boolean;
};
export type Source = {
  id: number;
  provider: string;
  root: string;
  state: string;
  last_scan: string | null;
  files: number;
  missing: number;
  conversations: number;
  quarantined: number;
};
export type Scan = { running: boolean; done: number; total: number; result: unknown };
export type Preview = { provider: string; root: string; files: number; bytes: number; skipped: number };
export type Resume = { command: string | null; cwd: string | null; problems: string[]; warnings: string[] };
export type Handoff = { markdown: string; hidden_secrets: number; estimated_tokens: number; conversation_tokens: number };
export type Memory = {
  id: number;
  project_id: number | null;
  kind: string;
  statement: string;
  status: string;
  extractor: string;
  confidence: number | null;
  revision: string | null;
  conflict: { id: number; statement: string } | null;
  evidence: { conversation_id: number; event_id: number; quote: string; at: string | null; role: string }[];
};
export type Snapshot = {
  cpu_percent: number;
  cores: number;
  memory_total: number;
  memory_used: number;
  memory_available: number;
  pressure: string | null;
  openpeak_memory: number | null;
  agents: { pid: number; name: string; cpu_percent: number; memory: number; managed: boolean }[];
};
export type Usage = { provider: string; day: string; input: number; cached: number; output: number };
export type Inference = { url: string; embed_model: string | null; chat_model: string | null; suggests_notes?: boolean };

export type LocalModel = {
  id: string;
  name: string;
  job: 'chat' | 'embed';
  license: string;
  bytes: number;
  memory: number;
  about: string;
  installed: boolean;
  to_download: number;
  recommended: boolean;
};
export type Preferences = { background: boolean; on_battery: boolean; local_only: boolean; memory_limit: number | null };
export type Intelligence = {
  supported: boolean;
  models: LocalModel[];
  config: Inference | null;
  preferences: Preferences;
  study: { running: boolean; task: string; done: number; total: number; found: number; note: string | null };
  waiting: number;
  loaded: string[];
  download: { id: string; bytes: number } | null;
};
export type Similar = { id: number; title: string; provider: string; last_at: string | null; project_id: number | null; project: string | null; distance: number };
export type Unfinished = { id: number; title: string; unfinished: string; provider: string; project: string | null; last_at: string | null };
export type Insight = { role: string; kind: string; text: string; count: number; conversations: number[] };

export class ApiError extends Error {
  constructor(
    public code: string,
    message: string,
  ) {
    super(message);
  }
}

export const native = isTauri();

/** Calls the local service. In browser tests a bridge stands in for the desktop shell. */
export async function call<T>(method: string, params: Record<string, unknown> | null = null): Promise<T> {
  try {
    if (native) return await invoke<T>('rpc', { method, params });
    const r = await fetch('/rpc', { method: 'POST', body: JSON.stringify({ method, params }) });
    const body = await r.json();
    if (body.error) throw body.error;
    return body.ok as T;
  } catch (e) {
    const x = e as { code?: string; message?: string };
    throw new ApiError(x.code ?? 'INTERNAL', x.message ?? 'The OpenPeak service is not reachable');
  }
}

export const shell = {
  reveal: (id: number) => invoke<void>('reveal', { id }),
  exportTo: (id: number) => invoke<string | null>('export_conversation', { id }),
  shortcut: () => invoke<{ keys: string; error: string | null }>('get_shortcut'),
  setShortcut: (keys: string) => invoke<void>('set_shortcut', { keys }),
};
