import { listen } from '@tauri-apps/api/event';
import { Activity, BookmarkCheck, Folder, House, Lock, MessagesSquare, Plug, Search as SearchIcon, Settings as SettingsIcon } from 'lucide-react';
import { type FormEvent, useCallback, useEffect, useState } from 'react';
import { type ApiError, type Status, call, native } from './api';
import { Agents } from './screens/Agents';
import { ConversationView, Conversations } from './screens/Conversations';
import { MemoryScreen } from './screens/Memory';
import { Overview } from './screens/Overview';
import { Projects } from './screens/Projects';
import { Resources } from './screens/Resources';
import { Settings } from './screens/Settings';
import { Search } from './Search';
import { Failure, Loading, useCall } from './ui';

const SCREENS = {
  Overview: House,
  Conversations: MessagesSquare,
  Projects: Folder,
  Memory: BookmarkCheck,
  Agents: Plug,
  Resources: Activity,
  Settings: SettingsIcon,
};
export type Screen = keyof typeof SCREENS;
export type Nav = { go: (s: Screen, project?: number) => void; open: (id: number, event?: number | null) => void; toast: (t: string, undo?: boolean) => void; search: () => void };

export function App() {
  const { data: status, error, reload } = useCall<Status>('status');
  const [screen, setScreen] = useState<Screen>('Overview');
  const [project, setProject] = useState<number>();
  const [conversation, setConversation] = useState<{ id: number; event?: number | null }>();
  const [searching, setSearching] = useState(false);
  const [toast, setToast] = useState<{ text: string; undo?: boolean }>();
  const [version, setVersion] = useState(0);

  const go = useCallback((s: Screen, p?: number) => {
    setScreen(s);
    setProject(p);
    setConversation(undefined);
  }, []);
  const open = useCallback((id: number, event?: number | null) => {
    setConversation({ id, event });
    setSearching(false);
  }, []);
  const nav: Nav = { go, open, toast: (text, undo) => setToast({ text, undo }), search: () => setSearching(true) };

  useEffect(() => {
    const key = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'k') {
        e.preventDefault();
        setSearching(true);
      }
    };
    addEventListener('keydown', key);
    const off = native ? listen('open-search', () => setSearching(true)) : undefined;
    return () => {
      removeEventListener('keydown', key);
      off?.then((f) => f());
    };
  }, []);

  useEffect(() => {
    if (!toast) return;
    const t = setTimeout(() => setToast(undefined), toast.undo ? 10000 : 5000);
    return () => clearTimeout(t);
  }, [toast]);

  if (error && !status) return <Failure error={error} retry={reload} />;
  if (!status) return <Loading />;
  if (!status.workspace) return <Unlock status={status} done={reload} />;

  return (
    <div className="app">
      <div className="titlebar" data-tauri-drag-region />
      <nav aria-label="Main">
        <button className="find" onClick={() => setSearching(true)}>
          <SearchIcon aria-hidden="true" /> <span>Search</span> <kbd>⌘K</kbd>
        </button>
        {(Object.keys(SCREENS) as Screen[]).map((s) => {
          const Icon = SCREENS[s];
          return (
            <button key={s} className={s} title={s} aria-current={screen === s ? 'page' : undefined} onClick={() => go(s)}>
              <Icon aria-hidden="true" /> <span>{s}</span>
            </button>
          );
        })}
        <div className="where">
          <span>{status.workspace.name}</span>
          <button
            title="Lock this workspace"
            onClick={async () => {
              await call('workspace.lock');
              location.reload();
            }}
          >
            <Lock aria-hidden="true" /> <span>Lock</span>
          </button>
        </div>
      </nav>
      <main key={version} tabIndex={0}>
        {conversation ? (
          <ConversationView key={conversation.id} {...conversation} nav={nav} back={() => setConversation(undefined)} />
        ) : (
          <>
            {screen === 'Overview' && <Overview nav={nav} only={status.workspaces.length === 1} />}
            {screen === 'Conversations' && <Conversations key={project} project={project} nav={nav} />}
            {screen === 'Projects' && <Projects nav={nav} />}
            {screen === 'Agents' && <Agents nav={nav} />}
            {screen === 'Memory' && <MemoryScreen nav={nav} />}
            {screen === 'Resources' && <Resources />}
            {screen === 'Settings' && <Settings nav={nav} status={status} />}
          </>
        )}
      </main>
      {searching && <Search open={open} close={() => setSearching(false)} />}
      <div className="toast" role="status">
        {toast && (
          <p>
            {toast.text}
            {toast.undo && (
              <button
                onClick={async () => {
                  const r = await call<{ undone: string | null }>('undo');
                  setToast({ text: r.undone ? `Undone: ${r.undone.toLowerCase()}` : 'Nothing to undo' });
                  setVersion((v) => v + 1);
                }}
              >
                Undo
              </button>
            )}
          </p>
        )}
      </div>
    </div>
  );
}

function Unlock({ status, done }: { status: Status; done: () => void }) {
  const [creating, setCreating] = useState(status.workspaces.length === 0);
  const [id, setId] = useState(status.workspaces[0]?.id ?? '');
  const [usePass, setUsePass] = useState(false);
  const [error, setError] = useState<ApiError>();
  const [busy, setBusy] = useState(false);
  const [slow, setSlow] = useState(false);
  useEffect(() => {
    if (!busy) return setSlow(false);
    const t = setTimeout(() => setSlow(true), 1500);
    return () => clearTimeout(t);
  }, [busy]);
  const needsPass = creating ? usePass : status.workspaces.find((w) => w.id === id)?.protection === 'passphrase';
  const submit = async (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const f = new FormData(e.currentTarget);
    const passphrase = needsPass ? String(f.get('passphrase')) : null;
    setBusy(true);
    setError(undefined);
    try {
      await (creating ? call('workspace.create', { name: String(f.get('name')), passphrase }) : call('workspace.unlock', { id, passphrase }));
      done();
    } catch (x) {
      setError(x as ApiError);
      setBusy(false);
    }
  };
  return (
    <main className="welcome">
      <div className="titlebar" data-tauri-drag-region />
      <svg viewBox="0 0 400 120" aria-hidden="true">
        <polyline points="0,112 48,86 80,98 132,40 158,66 204,12 246,72 278,54 330,100 362,88 400,112" />
      </svg>
      <h1>{creating ? 'Find work you have already done' : 'Welcome back'}</h1>
      <p>
        {creating
          ? 'OpenPeak brings your past AI conversations together so you can search and continue them. It keeps an encrypted copy on this computer and never changes the originals.'
          : 'Unlock a workspace to see its conversations.'}
      </p>
      <form onSubmit={submit}>
        {creating ? (
          <>
            <label>
              Workspace name
              <input name="name" defaultValue="Personal" required maxLength={80} />
            </label>
            <label className="check">
              <input type="checkbox" checked={usePass} onChange={(e) => setUsePass(e.target.checked)} />
              Protect with a passphrase instead of the system keychain
            </label>
          </>
        ) : (
          <label>
            Workspace
            <select value={id} onChange={(e) => setId(e.target.value)}>
              {status.workspaces.map((w) => (
                <option key={w.id} value={w.id}>
                  {w.name}
                </option>
              ))}
            </select>
          </label>
        )}
        {needsPass && (
          <label>
            Passphrase
            <input name="passphrase" type="password" required minLength={creating ? 10 : 1} autoComplete="off" />
            {creating && <small>At least 10 characters. It cannot be recovered if you lose it.</small>}
          </label>
        )}
        {error && (
          <p className="error" role="alert">
            {error.message}
          </p>
        )}
        <button className="primary" disabled={busy}>
          {creating ? 'Create workspace' : busy ? 'Unlocking…' : 'Unlock'}
        </button>
        <p className="hint" role="status">
          {slow && !creating && 'Still working. After an update, OpenPeak first makes a safety copy of your workspace. A large one can take a few minutes, so keep the app open.'}
        </p>
        {status.workspaces.length > 0 && (
          <button type="button" className="quiet" onClick={() => setCreating(!creating)}>
            {creating ? 'Open an existing workspace' : 'Create another workspace'}
          </button>
        )}
      </form>
    </main>
  );
}
