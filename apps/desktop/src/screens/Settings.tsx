import { save as pickNew } from '@tauri-apps/plugin-dialog';
import { type KeyboardEvent, useEffect, useState } from 'react';
import type { Nav } from '../App';
import { type ApiError, type Inference, type Status, call, native, shell } from '../api';
import { useCall } from '../ui';
import { LocalIntelligence } from './Intelligence';

export function Settings({ nav, status }: { nav: Nav; status: Status }) {
  return (
    <>
      <h1>Settings</h1>
      {native && <Shortcut nav={nav} />}
      <LocalIntelligence nav={nav}>
        <Model nav={nav} />
      </LocalIntelligence>
      <Backup nav={nav} />
      <section>
        <h2>Privacy</h2>
        <p>
          This workspace is encrypted and protected by {status.workspace?.protection === 'passphrase' ? 'your passphrase' : 'the system keychain'}. OpenPeak collects no usage data. It
          connects to other computers only to download a model you picked, never with your conversations. It cannot encrypt or delete the original files kept by Claude Code, Codex or other tools.
        </p>
        <p className="hint">Version {status.version}</p>
      </section>
    </>
  );
}

const SYMBOLS: Record<string, string> = { CmdOrCtrl: '⌘', Cmd: '⌘', Ctrl: '⌃', Alt: '⌥', Shift: '⇧' };
const pretty = (keys: string) =>
  keys
    .split('+')
    .map((k) => SYMBOLS[k] ?? k.replace(/^(Key|Digit)/, ''))
    .join(' ');

function Shortcut({ nav }: { nav: Nav }) {
  const [state, set] = useState<{ keys: string; error: string | null }>();
  const load = () => shell.shortcut().then(set, () => undefined);
  useEffect(() => void load(), []);
  if (!state) return null;
  // Keys without Cmd, Ctrl or Option keep their usual meaning, so Tab still moves on.
  const press = (e: KeyboardEvent) => {
    if (!(e.metaKey || e.ctrlKey || e.altKey) || /^(Meta|Control|Alt|Shift)/.test(e.key)) return;
    e.preventDefault();
    e.stopPropagation();
    const keys = [e.metaKey && 'Cmd', e.ctrlKey && 'Ctrl', e.altKey && 'Alt', e.shiftKey && 'Shift', e.code].filter(Boolean).join('+');
    shell
      .setShortcut(keys)
      .then(() => nav.toast('Shortcut saved'), (x: ApiError) => nav.toast(x.message))
      .then(load);
  };
  return (
    <section>
      <h2>Search from anywhere</h2>
      <p>Opens OpenPeak’s search from any app. To change it, click the box and press the new keys together.</p>
      <label className="keys">
        Shortcut
        <input readOnly value={pretty(state.keys)} onKeyDown={press} />
      </label>
      {state.error && <p className="error">{state.error}</p>}
    </section>
  );
}

function Model({ nav }: { nav: Nav }) {
  const saved = useCall<Inference | null>('inference.get');
  const [url, setUrl] = useState('http://127.0.0.1:11434');
  const [models, setModels] = useState<string[]>();
  const [error, setError] = useState<string>();
  const find = (at: string) =>
    call<string[]>('inference.models', { url: at }).then(
      (m) => {
        setModels(m);
        setError(m.length ? undefined : 'The server is running but has no models.');
      },
      (e: ApiError) => {
        setModels(undefined);
        setError(e.message);
      },
    );
  useEffect(() => {
    if (saved.data && saved.data.url !== 'built-in') {
      setUrl(saved.data.url);
      find(saved.data.url);
    }
  }, [saved.data]);
  const save = (config: Inference) =>
    call('inference.set', { config }).then(
      () => {
        nav.toast('Local model saved');
        saved.reload();
      },
      (e: ApiError) => setError(e.message),
    );
  return (
    <>
      <p>For example Ollama, LM Studio or llama.cpp on this computer. OpenPeak refuses addresses on other computers.</p>
      <form
        className="inline"
        onSubmit={(e) => {
          e.preventDefault();
          find(url);
        }}
      >
        <label>
          Server address
          <input value={url} onChange={(e) => setUrl(e.target.value)} spellCheck={false} />
        </label>
        <button>Find models</button>
      </form>
      {error && (
        <p className="error" role="alert">
          {error}
        </p>
      )}
      {!!models?.length && (
        <form
          key={JSON.stringify(saved.data)}
          className="inline"
          onSubmit={(e) => {
            e.preventDefault();
            const f = new FormData(e.currentTarget);
            save({ url, embed_model: String(f.get('embed')) || null, chat_model: String(f.get('chat')) || null });
          }}
        >
          {(['embed', 'chat'] as const).map((k) => (
            <label key={k}>
              {k === 'embed' ? 'For searching by meaning' : 'For understanding conversations'}
              <select name={k} defaultValue={(k === 'embed' ? saved.data?.embed_model : saved.data?.chat_model) ?? ''}>
                <option value="">None</option>
                {models.map((m) => (
                  <option key={m}>{m}</option>
                ))}
              </select>
            </label>
          ))}
          <button className="primary">Save models</button>
        </form>
      )}
    </>
  );
}

function Backup({ nav }: { nav: Nav }) {
  const [error, setError] = useState<string>();
  const [path, setPath] = useState('');
  return (
    <section>
      <h2>Backup</h2>
      <p>Saves an encrypted copy of this workspace to a new folder. You will need the passphrase to restore it.</p>
      <form
        className="inline"
        onSubmit={(e) => {
          e.preventDefault();
          const form = e.currentTarget;
          const f = new FormData(form);
          call('workspace.backup', { path: f.get('path'), passphrase: f.get('passphrase') }).then(
            () => {
              setError(undefined);
              form.reset();
              setPath('');
              nav.toast('Backup saved');
            },
            (x: ApiError) => setError(x.message),
          );
        }}
      >
        <label>
          New folder
          <input name="path" required placeholder="/Users/you/Documents/openpeak-backup" spellCheck={false} value={path} onChange={(e) => setPath(e.target.value)} />
        </label>
        {native && (
          <button type="button" onClick={() => pickNew({ title: 'Where to save the backup', defaultPath: 'OpenPeak backup' }).then((p) => p && setPath(p))}>
            Choose…
          </button>
        )}
        <label>
          Backup passphrase
          <input name="passphrase" type="password" required minLength={10} autoComplete="off" />
        </label>
        <button>Save backup</button>
      </form>
      {error && (
        <p className="error" role="alert">
          {error}
        </p>
      )}
    </section>
  );
}
