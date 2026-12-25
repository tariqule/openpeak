import { ChevronLeft, FolderOpen, Forward, Pin, Play } from 'lucide-react';
import { Fragment, useEffect, useRef, useState } from 'react';
import type { Nav } from '../App';
import { type ApiError, type Conversation, type Event, type Handoff, type Hit, type Page, type Project, type Resume, type Similar, call, native, shell } from '../api';
import { Formatted } from '../Markdown';
import { CopyButton, Failure, Loading, Marked, Menu, Modal, Notice, Provider, Ridge, period, plural, providerName, providers, useCall, when } from '../ui';

const CATEGORIES = ['Debugging', 'Feature', 'Review', 'Refactoring', 'Testing', 'Documentation', 'Infrastructure', 'Design', 'Research'];

export function Row({ hit, nav }: { hit: Hit; nav: Nav }) {
  return (
    <li>
      <button className="row" onClick={() => nav.open(hit.id, hit.event_id)}>
        <Ridge points={hit.ridge} provider={hit.provider} />
        <span className="body">
          <strong>
            {hit.pinned && (
              <>
                <Pin className="pin" aria-hidden="true" /> <span className="hidden">Pinned: </span>
              </>
            )}
            {hit.title}
          </strong>
          {hit.snippet && (
            <span className="snippet">
              <Marked text={hit.snippet} />
            </span>
          )}
          <span className="meta">
            <Provider id={hit.provider} />
            {hit.project && <span>{hit.project}</span>}
            {hit.branch && <span className="branch">{hit.branch}</span>}
            {hit.category && <span>{hit.category}</span>}
          </span>
        </span>
        <time>{when(hit.last_at)}</time>
      </button>
    </li>
  );
}

export function Conversations({ project, nav }: { project?: number; nav: Nav }) {
  const [text, setText] = useState('');
  const [filter, setFilter] = useState<Record<string, unknown>>({ project });
  const [pages, setPages] = useState<Page[]>([]);
  const [error, setError] = useState<ApiError>();
  const [turn, setTurn] = useState(0);
  const { data: projects } = useCall<Project[]>('project.list');
  const asked = useRef(0);
  const load = (offset: number) => {
    const n = ++asked.current;
    call<Page>('search', { query: text, ...filter, offset }).then(
      (p) => {
        if (n !== asked.current) return;
        setError(undefined);
        setPages((old) => (offset ? [...old, p] : [p]));
      },
      (e) => n === asked.current && setError(e),
    );
  };
  // biome-ignore lint: `load` reads the values listed here.
  useEffect(() => {
    const t = setTimeout(() => load(0), text ? 150 : 0);
    return () => clearTimeout(t);
  }, [text, filter, turn]);
  const set = (key: string, value: unknown) => setFilter((f) => ({ ...f, [key]: value || undefined }));
  const hits = pages.flatMap((p) => p.hits);
  const last = pages.at(-1);
  const filtered = text || Object.values(filter).some(Boolean);
  return (
    <>
      <h1>Conversations</h1>
      <form className="filters" onSubmit={(e) => e.preventDefault()}>
        <input type="search" aria-label="Search" placeholder="Search messages, commands and results" value={text} onChange={(e) => setText(e.target.value)} />
        <select aria-label="Source" onChange={(e) => set('provider', e.target.value)}>
          <option value="">All sources</option>
          {providers.map((p) => (
            <option key={p} value={p}>
              {providerName(p)}
            </option>
          ))}
        </select>
        <select aria-label="Project" value={String(filter.project ?? '')} onChange={(e) => set('project', Number(e.target.value))}>
          <option value="">All projects</option>
          {projects?.map((p) => (
            <option key={p.id} value={p.id}>
              {p.name}
            </option>
          ))}
        </select>
        <select aria-label="Category" onChange={(e) => set('category', e.target.value)}>
          <option value="">All categories</option>
          {CATEGORIES.map((c) => (
            <option key={c}>{c}</option>
          ))}
        </select>
        <label className="check">
          <input type="checkbox" onChange={(e) => set('archived', e.target.checked)} /> Archived
        </label>
      </form>
      {error ? (
        <Failure error={error} retry={() => setTurn(turn + 1)} />
      ) : !last ? (
        <Loading />
      ) : hits.length === 0 ? (
        filtered ? (
          <Notice title="No matches">Try fewer words, or clear a filter.</Notice>
        ) : (
          <Notice title="No conversations yet" action={<button onClick={() => nav.go('Agents')}>Choose what to import</button>}>
            Approve a source and its conversations will appear here.
          </Notice>
        )
      ) : (
        <>
          {!last.exact && <p className="hint">No message has all of these words. These are the closest matches.</p>}
          <ul className="rows">
            {hits.map((h, i) => {
              // Search results are in order of relevance, so dates would jump around. Pinned ones come first.
              const label = (x?: Hit) => (!x || text ? '' : x.pinned ? 'Pinned' : period(x.last_at));
              return (
                <Fragment key={h.id}>
                  {label(h) !== label(hits[i - 1]) && (
                    <li className="period">
                      <h2>{label(h)}</h2>
                    </li>
                  )}
                  <Row hit={h} nav={nav} />
                </Fragment>
              );
            })}
          </ul>
          {last.next !== null && <button onClick={() => load(last.next!)}>Show more</button>}
        </>
      )}
    </>
  );
}

const LONG = 1500;

/** What a person typed, exactly. Long pastes are cut short until asked for. */
function Long({ text, open }: { text: string; open: boolean }) {
  const [all, setAll] = useState(open || text.length <= LONG * 1.2);
  return (
    <>
      <div className="text">{all ? text : `${text.slice(0, LONG)}…`}</div>
      {!all && (
        <button className="quiet" onClick={() => setAll(true)}>
          Show all of this message
        </button>
      )}
    </>
  );
}

/** Tool calls and reasoning between two messages, folded into one line. */
function Steps({ events, target }: { events: Event[]; target?: number | null }) {
  const [open, setOpen] = useState(events.some((e) => e.id === target));
  const tools = [...new Set(events.flatMap((e) => (e.kind === 'tool_use' && e.tool ? [e.tool] : [])))];
  return (
    <details className="steps" open={open} onToggle={(e) => e.target === e.currentTarget && setOpen(e.currentTarget.open)}>
      <summary>
        {plural(events.length, 'step')}
        {tools.length > 0 && `: ${tools.slice(0, 4).join(', ')}${tools.length > 4 ? ' and more' : ''}`}
      </summary>
      {open && events.map((e) => <Message key={e.id} e={e} target={e.id === target} />)}
    </details>
  );
}

const isStep = (e: Event) => e.kind !== 'text' && e.kind !== 'attachment';

/** Joins neighbouring steps, so what was said stands out from how it was done. */
function grouped(events: Event[]): Event[][] {
  const out: Event[][] = [];
  for (const e of events) {
    if (e.kind === 'meta') continue;
    const last = out.at(-1);
    if (last && isStep(e) && isStep(last[0]!)) last.push(e);
    else out.push([e]);
  }
  return out;
}

const ROLES: Record<string, string> = { user: 'You', assistant: 'Agent', tool: 'Tool', system: 'System', unknown: 'Unrecognized record' };

function Message({ e, target }: { e: Event; target: boolean }) {
  const ref = useRef<HTMLElement>(null);
  useEffect(() => {
    if (target) ref.current?.scrollIntoView({ block: 'center' });
  }, [target]);
  const label = e.kind === 'thinking' ? 'Agent’s reasoning' : e.kind === 'tool_use' ? `Tool call: ${e.tool ?? 'unknown'}` : e.kind === 'tool_result' ? 'Tool result' : ROLES[e.role];
  const folded = isStep(e);
  return (
    <article ref={ref} className={`message ${folded ? 'folded' : e.role} ${target ? 'target' : ''}`}>
      {folded ? (
        <details open={target}>
          <summary>
            {label} <span className="peek">{e.text.slice(0, 100)}</span>
          </summary>
          <pre>{e.text}</pre>
        </details>
      ) : (
        <>
          <header>
            <strong>{label}</strong> <time>{e.at ? new Date(e.at).toLocaleString() : 'Time not recorded'}</time>
          </header>
          {e.role === 'assistant' ? (
            <div className="text formatted">
              <Formatted text={e.text} />
            </div>
          ) : (
            <Long text={e.text} open={target} />
          )}
        </>
      )}
    </article>
  );
}

export function ConversationView({ id, event, nav, back }: { id: number; event?: number | null; nav: Nav; back: () => void }) {
  const { data: c, error, reload } = useCall<Conversation>('conversation.get', { id });
  const [more, setMore] = useState<{ events: Event[]; next: number | null }>();
  const [problem, setProblem] = useState<ApiError>();
  const [show, setShow] = useState<'resume' | 'handoff' | 'purge'>();
  const [busy, setBusy] = useState(false);
  const { data: projects } = useCall<Project[]>('project.list');
  const events = c ? [...c.events, ...(more?.events ?? [])] : [];
  const next = more ? more.next : (c?.next ?? null);
  const { data: similar } = useCall<Similar[]>('conversation.similar', { id });
  const load = async () => {
    const p = await call<Conversation>('conversation.get', { id, after: next });
    setMore((m) => ({ events: [...(m?.events ?? []), ...p.events], next: p.next }));
  };
  // A search result can be far down a long conversation, so load up to it.
  // biome-ignore lint: `load` changes on every render.
  useEffect(() => {
    if (event && next !== null && !events.some((e) => e.id >= event)) load().catch(setProblem);
  }, [c, more]);
  const change = async (field: string, value: unknown, said: string) => {
    try {
      await call('conversation.set', { id, field, value });
      nav.toast(said, true);
      if (field === 'deleted') back();
      else reload();
    } catch (e) {
      setProblem(e as ApiError);
    }
  };
  if (error && !c) return <Failure error={error} retry={reload} />;
  if (!c) return <Loading />;
  return (
    <div className="conversation">
      <section aria-label="Conversation">
        <button className="back" onClick={back}>
          <ChevronLeft aria-hidden="true" /> Back
        </button>
        <h1 className="hidden">{c.title}</h1>
        <input
          className="title"
          aria-label="Title"
          defaultValue={c.title}
          key={c.title}
          maxLength={200}
          onKeyDown={(e) => e.key === 'Enter' && e.currentTarget.blur()}
          onBlur={(e) => e.target.value.trim() && e.target.value !== c.title && change('title', e.target.value, 'Conversation renamed')}
        />
        {c.original_title && (
          <p className="hint">
            Title suggested by a local model.{' '}
            <button className="quiet" onClick={() => change('title', c.original_title, 'Original title restored')}>
              Use the original
            </button>
          </p>
        )}
        <div className="actions">
          <button className="primary" onClick={() => setShow('resume')}>
            <Play aria-hidden="true" /> Resume
          </button>
          <button onClick={() => setShow('handoff')}>
            <Forward aria-hidden="true" /> Hand off to another agent
          </button>
          <Menu label="More">
            <button onClick={() => change('pinned', !c.pinned, c.pinned ? 'Unpinned' : 'Pinned')}>{c.pinned ? 'Unpin' : 'Pin to top'}</button>
            <button onClick={() => change('archived', !c.archived, c.archived ? 'Moved out of the archive' : 'Archived')}>{c.archived ? 'Unarchive' : 'Archive'}</button>
            {native && <button onClick={() => shell.exportTo(id).then((p) => p && nav.toast(`Exported to ${p}`), setProblem)}>Export as a file</button>}
            <hr />
            <button onClick={() => change('deleted', true, 'Deleted from OpenPeak. The original is unchanged')}>Delete</button>
            <button className="danger" onClick={() => setShow('purge')}>
              Delete permanently
            </button>
          </Menu>
        </div>
        {problem && (
          <p className="error" role="alert">
            {problem.message}
          </p>
        )}
        {c.summary && (
          <p className="summary">
            {c.summary} <small>Written by a local model. Check it against the messages.</small>
          </p>
        )}
        {c.unfinished && (
          <p className="summary">
            Possibly unfinished: {c.unfinished}{' '}
            <button className="quiet" onClick={() => change('unfinished', null, 'Marked as finished')}>
              Mark as finished
            </button>
          </p>
        )}
        <div className="messages">
          {grouped(events).map((g) =>
            // The size is part of the key so that a group opens if the message searched for is loaded into it later.
            isStep(g[0]!) ? <Steps key={`${g[0]!.id}-${g.length}`} events={g} target={event} /> : <Message key={g[0]!.id} e={g[0]!} target={g[0]!.id === event} />,
          )}
        </div>
        {next !== null && <button onClick={() => load().catch(setProblem)}>Show more messages</button>}
      </section>
      <aside aria-label="Details">
        <dl>
          <dt>Source</dt>
          <dd>
            <Provider id={c.provider} /> {c.tool_version}
          </dd>
          <dt>Project</dt>
          <dd>
            <select aria-label="Project" value={c.project_id ?? ''} onChange={(e) => change('project', Number(e.target.value), 'Conversation moved')}>
              {c.project_id === null && <option value="">None</option>}
              {projects?.map((p) => (
                <option key={p.id} value={p.id}>
                  {p.name}
                </option>
              ))}
            </select>
          </dd>
          <dt>Category</dt>
          <dd>
            <select aria-label="Category" value={c.category ?? ''} onChange={(e) => change('category', e.target.value || null, 'Category changed')}>
              <option value="">Automatic</option>
              {[...new Set([...CATEGORIES, ...(c.category ? [c.category] : [])])].map((x) => (
                <option key={x}>{x}</option>
              ))}
            </select>
          </dd>
          <dt>Started in</dt>
          <dd className="path">{c.cwd ?? 'Not recorded'}</dd>
          <dt>Branch at the time</dt>
          <dd>{c.branch ?? 'Not recorded'}</dd>
          <dt>Last active</dt>
          <dd>{c.last_at ? new Date(c.last_at).toLocaleString() : 'Not recorded'}</dd>
          {c.tags.length > 0 && (
            <>
              <dt>Topics</dt>
              <dd>{c.tags.join(', ')}</dd>
            </>
          )}
          <dt>Original</dt>
          <dd className="path">
            {c.source_missing ? 'No longer available. OpenPeak still has its copy.' : c.source_path}
            {c.url && ` ${c.url}`}
          </dd>
        </dl>
        {c.related.length > 0 && (
          <>
            <h2>Used the same files</h2>
            <ul className="links">
              {c.related.map((r) => (
                <li key={r.id}>
                  <button className="quiet" onClick={() => nav.open(r.id)}>
                    {r.title}
                  </button>
                  <small>
                    {providerName(r.provider)}, {plural(r.shared, 'file')}
                  </small>
                </li>
              ))}
            </ul>
          </>
        )}
        {!!similar?.length && (
          <>
            <h2>About the same thing</h2>
            <ul className="links">
              {similar.map((r) => (
                <li key={r.id}>
                  <button className="quiet" onClick={() => nav.open(r.id)}>
                    {r.title}
                  </button>
                  <small>
                    {providerName(r.provider)}
                    {r.project && `, ${r.project}`}
                  </small>
                </li>
              ))}
            </ul>
            {c.project_id === null && similar[0]!.project_id !== null && (
              <button onClick={() => change('project', similar[0]!.project_id, 'Conversation moved')}>Move to {similar[0]!.project}</button>
            )}
          </>
        )}
        {c.subagents.length > 0 && (
          <>
            <h2>Helper agents</h2>
            <ul className="links">
              {c.subagents.map((s) => (
                <li key={s.id}>
                  <button className="quiet" onClick={() => nav.open(s.id)}>
                    {s.title ?? 'Untitled'}
                  </button>
                </li>
              ))}
            </ul>
          </>
        )}
        <button
          disabled={busy}
          onClick={async () => {
            setBusy(true);
            setProblem(undefined);
            await call('conversation.summarize', { id }).then(reload, setProblem);
            setBusy(false);
          }}
        >
          {busy ? 'Summarizing…' : 'Summarize with local model'}
        </button>
      </aside>
      {show === 'resume' && <ResumeDialog id={id} close={() => setShow(undefined)} />}
      {show === 'handoff' && <HandoffDialog id={id} close={() => setShow(undefined)} />}
      {show === 'purge' && (
        <Modal title="Delete permanently?" close={() => setShow(undefined)}>
          <p>This removes OpenPeak’s copy, its search entries and any unconfirmed memories based on it. You cannot undo this. The original file stays where it is, and future imports will skip it.</p>
          <button
            className="danger"
            onClick={() =>
              call('conversation.purge', { id }).then(() => {
                nav.toast('Deleted permanently');
                back();
              }, setProblem)
            }
          >
            Delete permanently
          </button>
        </Modal>
      )}
    </div>
  );
}

export function ResumeDialog({ id, close }: { id: number; close: () => void }) {
  const { data: r, error, reload } = useCall<Resume>('conversation.resume', { id });
  return (
    <Modal title="Resume in the original tool" close={close}>
      {error && <Failure error={error} retry={reload} />}
      {r?.problems.map((p) => (
        <p key={p} className="error">
          {p}
        </p>
      ))}
      {r?.warnings.map((w) => (
        <p key={w} className="warning">
          {w}
        </p>
      ))}
      {r?.command && (
        <>
          <p>Run this in a terminal. OpenPeak does not run it for you.</p>
          <pre>{r.command}</pre>
          <CopyButton text={r.command} label="Copy command" />
          {native && (
            <button onClick={() => shell.reveal(id)}>
              <FolderOpen aria-hidden="true" /> Show folder
            </button>
          )}
        </>
      )}
      {r && !r.command && <p>You can still hand the work off to another agent.</p>}
    </Modal>
  );
}

function HandoffDialog({ id, close }: { id: number; close: () => void }) {
  const { data: h, error, reload } = useCall<Handoff>('conversation.handoff', { id });
  return (
    <Modal title="Hand off to another agent" close={close}>
      {error && <Failure error={error} retry={reload} />}
      {!h && !error && <Loading />}
      {h && (
        <>
          <p>
            Paste this into any agent. About {h.estimated_tokens.toLocaleString()} tokens
            {h.conversation_tokens > h.estimated_tokens && ` instead of ${h.conversation_tokens.toLocaleString()} for the whole conversation`}.
            {h.hidden_secrets > 0 && ` ${plural(h.hidden_secrets, 'likely secret')} hidden.`} Check it first: OpenPeak cannot recognize every secret.
          </p>
          <pre className="tall">{h.markdown}</pre>
          <CopyButton text={h.markdown} label="Copy handoff" />
        </>
      )}
    </Modal>
  );
}
