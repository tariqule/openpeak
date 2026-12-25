import { open as pick } from '@tauri-apps/plugin-dialog';
import { useCallback, useEffect, useRef, useState } from 'react';
import type { Nav } from '../App';
import { type Agent, type ApiError, type Preview, type Scan, type Source, call, native } from '../api';
import { Failure, Loading, Modal, bytes, plural, providerName, useCall, when } from '../ui';

/** Follows a running import. Also picks up one that started on another screen. */
export function useScan(finished: () => void) {
  const [scan, setScan] = useState<Scan>();
  const [error, setError] = useState<string>();
  const [turn, setTurn] = useState(0);
  const done = useRef(finished);
  done.current = finished;
  useEffect(() => {
    let live = true;
    let was = turn > 0;
    const look = async () => {
      const s = await call<Scan>('scan.status').catch(() => undefined);
      if (!live || !s) return;
      setScan(s);
      if (s.running) {
        was = true;
        setTimeout(look, 300);
      } else if (was) {
        const errors = Array.isArray(s.result) ? s.result.flatMap((r) => (r.error ? [r.error.message] : [])) : [];
        setError(errors.join(' ') || undefined);
        done.current();
      }
    };
    look();
    return () => {
      live = false;
    };
  }, [turn]);
  const start = useCallback(
    () =>
      call('scan.start').then(
        () => setTurn((t) => t + 1),
        (e: ApiError) => setError(e.message),
      ),
    [],
  );
  return { running: scan?.running ?? false, done: scan?.done ?? 0, total: scan?.total ?? 0, error, start };
}

const isFolder = (provider: string) => provider !== 'chatgpt' && provider !== 'claude_ai';

const state = (a: Agent) =>
  a.program && a.history ? 'Installed, with history' : a.program ? 'Installed, no history found' : a.history ? 'History found, but not its command' : 'Not found';

export function Agents({ nav }: { nav: Nav }) {
  const agents = useCall<Agent[]>('agent.detect');
  const sources = useCall<Source[]>('source.list');
  const [adding, setAdding] = useState<{ provider: string; path: string }>();
  const [removing, setRemoving] = useState<Source>();
  const scan = useScan(sources.reload);
  if (agents.error) return <Failure error={agents.error} retry={agents.reload} />;
  if (!agents.data || !sources.data) return <Loading />;
  const approved = sources.data.filter((s) => s.state !== 'revoked');
  const found = agents.data.filter((a) => (a.program || a.history) && !approved.some((s) => s.provider === a.provider));
  const missing = agents.data.filter((a) => !a.program && !a.history);
  return (
    <>
      <header className="head">
        <h1>Agents and sources</h1>
        {approved.length > 0 && (
          <button onClick={scan.start} disabled={scan.running}>
            {scan.running ? `Importing ${scan.done} of ${scan.total}` : 'Import new conversations'}
          </button>
        )}
        {scan.running && <button onClick={() => call('scan.cancel')}>Stop</button>}
      </header>
      {scan.error && (
        <p className="error" role="alert">
          {scan.error}
        </p>
      )}
      <section>
        <h2>Connected</h2>
        {approved.length === 0 ? (
          <p className="hint">Nothing yet. Choose a source below. OpenPeak reads nothing until you approve it.</p>
        ) : (
          <ul className="sources">
            {approved.map((s) => (
              <li key={s.id}>
                <div>
                  <strong>{providerName(s.provider)}</strong> <span className="path">{s.root}</span>
                  <p className="hint">
                    {s.state === 'unavailable' ? 'Not available right now. ' : ''}
                    {plural(s.conversations, 'conversation')} from {plural(s.files, 'file')}. {s.last_scan && s.files > 0 && s.conversations === 0 && 'Nobody wrote anything in them. '}
                    {s.last_scan ? `Last import ${when(s.last_scan)}.` : 'Not imported yet.'}
                    {s.quarantined > 0 && ` ${plural(s.quarantined, 'damaged record')} skipped.`}
                    {s.missing > 0 && ` ${plural(s.missing, 'original')} no longer there.`}
                  </p>
                </div>
                {isFolder(s.provider) && (
                  <button onClick={() => setAdding({ provider: s.provider, path: '' })} aria-label={`Add folder for ${providerName(s.provider)}`}>
                    Add folder
                  </button>
                )}
                <button onClick={() => setRemoving(s)}>Remove</button>
              </li>
            ))}
          </ul>
        )}
      </section>
      <section>
        <h2>On this computer</h2>
        <p className="hint">Found by name only. OpenPeak has not opened or run any of these.</p>
        <ul className="sources">
          {found.map((a) => (
            <li key={a.name}>
              <div>
                <strong>{a.name}</strong>
                <p className="hint">
                  {state(a)}
                  {!a.can_import && a.history && '. Import is not supported yet'}
                </p>
              </div>
              {a.can_import && a.history && (
                <button className="primary" onClick={() => setAdding({ provider: a.provider!, path: a.history! })} aria-label={`Review import of ${a.name}`}>
                  Review import
                </button>
              )}
            </li>
          ))}
        </ul>
        {missing.length > 0 && <p className="hint">Not found: {missing.map((a) => a.name).join(', ')}.</p>}
      </section>
      <section>
        <h2>Chat exports</h2>
        <p className="hint">Download your data from ChatGPT or Claude.ai, then choose the ZIP or conversations.json file. Gemini and Grok exports are not supported yet.</p>
        <div className="actions">
          <button onClick={() => setAdding({ provider: 'chatgpt', path: '' })}>Import from ChatGPT</button>
          <button onClick={() => setAdding({ provider: 'claude_ai', path: '' })}>Import from Claude.ai</button>
        </div>
      </section>
      {adding && (
        <Approve
          {...adding}
          close={() => setAdding(undefined)}
          done={() => {
            setAdding(undefined);
            sources.reload();
            scan.start();
          }}
        />
      )}
      {removing && (
        <Modal title="Remove this source?" close={() => setRemoving(undefined)}>
          <p>OpenPeak will stop reading {removing.root}. The original files are not changed either way.</p>
          <div className="actions">
            {[false, true].map((purge) => (
              <button
                key={String(purge)}
                className={purge ? 'danger' : 'primary'}
                onClick={async () => {
                  await call('source.revoke', { id: removing.id, purge }).then(
                    () => nav.toast(purge ? 'Source and its conversations removed' : 'Source removed. Its conversations are still here'),
                    (e: ApiError) => nav.toast(e.message),
                  );
                  setRemoving(undefined);
                  sources.reload();
                }}
              >
                {purge ? 'Remove source and its conversations' : 'Remove source, keep conversations'}
              </button>
            ))}
          </div>
        </Modal>
      )}
    </>
  );
}

function Approve({ provider, path: initial, close, done }: { provider: string; path: string; close: () => void; done: () => void }) {
  const folder = isFolder(provider);
  const [path, setPath] = useState(initial);
  const [error, setError] = useState<string>();
  const { data: p, error: bad } = useCall<Preview>('source.preview', { provider, path }, path !== '');
  const shown = p && !bad && path ? p : undefined;
  return (
    <Modal title={`Import from ${providerName(provider)}`} close={close}>
      <label>
        {folder ? 'Folder' : 'Exported file'}
        <input value={path} onChange={(e) => setPath(e.target.value)} spellCheck={false} />
      </label>
      {native && (
        <button
          onClick={async () => {
            const chosen = await pick({ directory: folder });
            if (typeof chosen === 'string') setPath(chosen);
          }}
        >
          Choose…
        </button>
      )}
      {path && bad && (
        <p className="error" role="alert">
          {bad.message}
        </p>
      )}
      {shown && (
        <p>
          OpenPeak will read {plural(shown.files, 'file')} ({bytes(shown.bytes)}) and keep an encrypted copy of the messages in this workspace. The copy stays until you delete it.
          Nothing leaves this computer.
          {shown.skipped > 0 && ` ${plural(shown.skipped, 'item')} will be skipped because they are links or cannot be read.`}
        </p>
      )}
      {error && (
        <p className="error" role="alert">
          {error}
        </p>
      )}
      <button className="primary" disabled={!shown || shown.files === 0} onClick={() => call('source.enable', { provider, path }).then(done, (e: ApiError) => setError(e.message))}>
        Approve and import
      </button>
    </Modal>
  );
}
