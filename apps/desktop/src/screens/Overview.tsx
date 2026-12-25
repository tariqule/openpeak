import { Play, Search as SearchIcon } from 'lucide-react';
import { useEffect, useState } from 'react';
import type { Nav } from '../App';
import { type Agent, type ApiError, type Memory, type Page, type Preview, type Project, type Source, type Unfinished, call } from '../api';
import { Failure, Loading, Notice, Provider, Ridge, bytes, plural, useCall, when } from '../ui';
import { ResumeDialog, Row } from './Conversations';
import { useScan } from './Agents';

export function Overview({ nav, only }: { nav: Nav; only: boolean }) {
  const recent = useCall<Page>('search', { query: '', limit: 20 });
  const projects = useCall<Project[]>('project.list');
  const sources = useCall<Source[]>('source.list');
  const memory = useCall<Memory[]>('memory.list', { status: 'candidate' });
  const open = useCall<Unfinished[]>('conversation.unfinished');
  const scan = useScan(() => {
    recent.reload();
    projects.reload();
    sources.reload();
  });
  const [resuming, setResuming] = useState(false);
  if (recent.error) return <Failure error={recent.error} retry={recent.reload} />;
  if (!recent.data || !sources.data) return <Loading />;
  if (sources.data.length === 0) {
    return (
      <FirstImport
        nav={nav}
        all={only}
        done={() => {
          sources.reload();
          scan.start();
        }}
      />
    );
  }
  // The list puts pinned conversations first; this page is about what was last worked on.
  const [latest, ...rest] = recent.data.hits.toSorted((a, b) => (b.last_at ?? '').localeCompare(a.last_at ?? '')).slice(0, 7);
  const lost = sources.data.filter((s) => s.state === 'unavailable');
  return (
    <>
      <header className="head">
        <h1>Pick up where you left off</h1>
        <button onClick={scan.start} disabled={scan.running}>
          {scan.running ? `Importing ${scan.done} of ${scan.total}` : 'Import new conversations'}
        </button>
      </header>
      <button className="ask" onClick={nav.search}>
        <SearchIcon aria-hidden="true" /> <span>Search everything you have discussed</span> <kbd>⌘K</kbd>
      </button>
      {scan.error && (
        <p className="error" role="alert">
          {scan.error}
        </p>
      )}
      {lost.map((s) => (
        <p key={s.id} className="warning">
          {s.root} is not available right now. Conversations imported from it are still here.
        </p>
      ))}
      {latest && (
        <article className="latest">
          <Ridge points={latest.ridge} provider={latest.provider} wide />
          <p className="meta">
            <Provider id={latest.provider} />
            {latest.project && <span>{latest.project}</span>}
            <span>{when(latest.last_at)}</span>
          </p>
          <h2>{latest.title}</h2>
          <div className="actions">
            <button className="primary" onClick={() => setResuming(true)}>
              <Play aria-hidden="true" /> Resume
            </button>
            <button onClick={() => nav.open(latest.id)}>Read conversation</button>
          </div>
        </article>
      )}
      {resuming && latest && <ResumeDialog id={latest.id} close={() => setResuming(false)} />}
      {rest.length > 0 && (
        <section>
          <h2>Before that</h2>
          <ul className="rows">
            {rest.map((h) => (
              <Row key={h.id} hit={h} nav={nav} />
            ))}
          </ul>
        </section>
      )}
      {!latest &&
        (scan.running ? (
          <Notice title="Importing your conversations">This page fills in when the import is done. You can keep using OpenPeak meanwhile.</Notice>
        ) : (
          <Notice title="No conversations yet">Import new conversations to fill this page.</Notice>
        ))}
      {!!memory.data?.length && (
        <p className="tip">
          <span>{plural(memory.data.length, 'possible fact')} found in your conversations. Confirm the ones worth keeping.</span>
          <button onClick={() => nav.go('Memory')}>Review</button>
        </p>
      )}
      {!!open.data?.length && (
        <section>
          <h2>Possibly unfinished</h2>
          <ul className="links">
            {open.data.map((u) => (
              <li key={u.id}>
                <button className="quiet" onClick={() => nav.open(u.id)}>
                  {u.unfinished}
                </button>
                <small>
                  {u.title}, {when(u.last_at)}
                </small>
              </li>
            ))}
          </ul>
        </section>
      )}
      <section>
        <h2>Projects</h2>
        <ul className="projects">
          {projects.data?.slice(0, 6).map((p) => (
            <li key={p.id}>
              <button className="row" onClick={() => nav.go('Conversations', p.id)}>
                <strong>{p.name}</strong>
                <span className="meta">
                  <span>{plural(p.conversations, 'conversation')}</span>
                  <span>{when(p.last_at)}</span>
                </span>
              </button>
            </li>
          ))}
        </ul>
      </section>
    </>
  );
}

type Found = Preview & { name: string; path: string };

/** The first thing a new workspace shows: every history on this computer, imported with one approval. */
function FirstImport({ nav, all, done }: { nav: Nav; all: boolean; done: () => void }) {
  const [found, setFound] = useState<Found[]>();
  const [left, setLeft] = useState<string[]>([]);
  const [error, setError] = useState<ApiError>();
  const [failed, setFailed] = useState<string>();
  const [busy, setBusy] = useState(false);
  const look = async () => {
    setError(undefined);
    try {
      const agents = (await call<Agent[]>('agent.detect')).filter((a) => a.can_import && a.history);
      const looked = await Promise.allSettled(
        agents.map(async (a) => ({ ...(await call<Preview>('source.preview', { provider: a.provider, path: a.history })), name: a.name, path: a.history! })),
      );
      const list = looked.flatMap((l) => (l.status === 'fulfilled' ? [l.value] : []));
      setFound(list);
      // A second workspace is usually there to keep work apart, so nothing is chosen for it.
      setLeft(all ? [] : list.map((f) => f.provider));
    } catch (e) {
      setError(e as ApiError);
    }
  };
  useEffect(() => {
    look();
  }, []);
  if (error) return <Failure error={error} retry={look} />;
  if (!found) return <Loading />;
  if (found.length === 0) {
    return (
      <>
        <h1>Overview</h1>
        <Notice title="No AI conversations found on this computer" action={<button className="primary" onClick={() => nav.go('Agents')}>Add a source</button>}>
          You can still import a ChatGPT or Claude.ai export, or choose a folder yourself.
        </Notice>
      </>
    );
  }
  const chosen = found.filter((f) => !left.includes(f.provider));
  const start = async () => {
    setBusy(true);
    const problems: string[] = [];
    for (const f of chosen) {
      await call('source.enable', { provider: f.provider, path: f.path }).catch((e: ApiError) => problems.push(`${f.name}: ${e.message}`));
    }
    setBusy(false);
    if (problems.length < chosen.length) {
      if (problems.length > 0) nav.toast(problems.join(' '));
      done();
    } else {
      setFailed(problems.join(' '));
    }
  };
  return (
    <>
      <h1>Import your conversations</h1>
      <p>
        OpenPeak found these on this computer and has not opened any of them. When you import, it keeps an encrypted copy of the messages in this workspace. The originals are not
        changed and nothing leaves this computer.
      </p>
      <ul className="sources">
        {found.map((f) => (
          <li key={f.provider}>
            <label className="check">
              <input
                type="checkbox"
                checked={!left.includes(f.provider)}
                onChange={(e) => setLeft(e.target.checked ? left.filter((p) => p !== f.provider) : [...left, f.provider])}
              />
              {f.name}
              <span className="hint">
                {plural(f.files, 'file')}, {bytes(f.bytes)}
              </span>
            </label>
          </li>
        ))}
      </ul>
      {failed && (
        <p className="error" role="alert">
          {failed}
        </p>
      )}
      <div className="actions">
        <button className="primary" disabled={busy || chosen.length === 0} onClick={start}>
          {chosen.length === found.length ? 'Import all' : `Import ${chosen.length} of ${found.length}`}
        </button>
        <button onClick={() => nav.go('Agents')}>Choose folders myself</button>
      </div>
    </>
  );
}
