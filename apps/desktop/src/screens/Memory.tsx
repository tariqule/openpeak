import { useState } from 'react';
import type { Nav } from '../App';
import { type ApiError, type Inference, type Insight, type Memory, type Project, call } from '../api';
import { Failure, Loading, Modal, Notice, plural, useCall, when } from '../ui';

const KINDS: Record<string, string> = {
  decision: 'Decision',
  solution: 'Solution',
  preference: 'Preference',
  convention: 'Convention',
  constraint: 'Constraint',
  correction: 'Correction',
  failed_attempt: 'Failed attempt',
  open_task: 'Open task',
  test_result: 'Test result',
  context: 'Context',
};
const STATUS: Record<string, string> = { candidate: 'Not reviewed', confirmed: 'Confirmed', rejected: 'Rejected', stale: 'Out of date', conflicting: 'Contradicted' };

const origin = (m: Memory) =>
  m.extractor === 'user' ? 'Added by you' : m.confidence === null ? 'Found by keywords, certainty unknown' : `Found by a local model, ${Math.round(m.confidence * 100)}% sure`;

const REPEATED: Record<string, string> = { repeated_request: 'Same request', repeated_error: 'Same error', large_output: 'Large outputs' };

export function MemoryScreen({ nav }: { nav: Nav }) {
  const projects = useCall<Project[]>('project.list');
  const [chosen, setChosen] = useState<number>();
  const [status, setStatus] = useState('');
  const [busy, setBusy] = useState(false);
  const [editing, setEditing] = useState<Memory>();
  const project = chosen ?? projects.data?.[0]?.id;
  const list = useCall<Memory[]>('memory.list', { project, status: status || null }, project !== undefined);
  const model = useCall<Inference | null>('inference.get').data?.suggests_notes;
  const repeated = useCall<Insight[]>('insights', { project }, project !== undefined);
  if (projects.error) return <Failure error={projects.error} retry={projects.reload} />;
  if (!projects.data) return <Loading />;
  if (project === undefined) return <Notice title="No projects yet">Import conversations first. Then OpenPeak can look for decisions, fixes and open tasks in them.</Notice>;
  const act = (method: string, params: Record<string, unknown>) => call(method, params).then(list.reload, (e: ApiError) => nav.toast(e.message));
  return (
    <>
      <h1>Memory</h1>
      <p className="hint">What your conversations say about each project. Only confirmed items are used in handoffs.</p>
      <div className="filters">
        <select aria-label="Project" value={project} onChange={(e) => setChosen(Number(e.target.value))}>
          {projects.data.map((p) => (
            <option key={p.id} value={p.id}>
              {p.name}
            </option>
          ))}
        </select>
        <select aria-label="Status" value={status} onChange={(e) => setStatus(e.target.value)}>
          <option value="">Any status</option>
          {Object.entries(STATUS).map(([k, v]) => (
            <option key={k} value={k}>
              {v}
            </option>
          ))}
        </select>
        <button
          disabled={busy}
          onClick={async () => {
            setBusy(true);
            if (model) {
              await call('intelligence.start', { project }).then(
                () => nav.toast('The local model is reading this project. New items appear here'),
                (e: ApiError) => nav.toast(e.message),
              );
            } else {
              await call<{ added: number }>('memory.extract', { id: project }).then(
                (r) => nav.toast(r.added ? `${plural(r.added, 'new item')} to review` : 'Nothing new found'),
                (e: ApiError) => nav.toast(e.message),
              );
            }
            setBusy(false);
            list.reload();
          }}
        >
          {busy ? 'Looking…' : 'Look for new items'}
        </button>
      </div>
      <form
        className="add"
        onSubmit={(e) => {
          e.preventDefault();
          const form = e.currentTarget;
          const f = new FormData(form);
          act('memory.add', { project, kind: f.get('kind'), statement: f.get('statement') }).then(() => form.reset());
        }}
      >
        <select name="kind" aria-label="Type" defaultValue="decision">
          {Object.entries(KINDS).map(([k, v]) => (
            <option key={k} value={k}>
              {v}
            </option>
          ))}
        </select>
        <input name="statement" aria-label="Something to remember" placeholder="Add something you know" required maxLength={4000} />
        <button>Add</button>
      </form>
      {list.error ? (
        <Failure error={list.error} retry={list.reload} />
      ) : !list.data ? (
        <Loading />
      ) : list.data.length === 0 ? (
        <Notice title="Nothing here">Look for new items, or add something you know.</Notice>
      ) : (
        <ul className="memories">
          {list.data.map((m) => (
            <li key={m.id} className={m.status}>
              <p className="meta">
                <strong>{KINDS[m.kind] ?? m.kind}</strong> <span>{STATUS[m.status] ?? m.status}</span> <span>{origin(m)}</span>
              </p>
              <p>{m.statement}</p>
              {m.evidence[0] && m.evidence[0].quote !== m.statement && (
                <blockquote>
                  {m.evidence[0].quote} <small>{m.evidence[0].role === 'user' ? 'You' : 'The agent'}, {when(m.evidence[0].at)}</small>
                </blockquote>
              )}
              {m.conflict && <p className="warning">A later note says otherwise: {m.conflict.statement}</p>}
              <div className="actions">
                {m.status !== 'confirmed' && (
                  <button className="primary" onClick={() => act('memory.review', { id: m.id, status: 'confirmed' })}>
                    Confirm
                  </button>
                )}
                {m.status === 'candidate' && <button onClick={() => act('memory.review', { id: m.id, status: 'rejected' })}>Reject</button>}
                {m.status === 'confirmed' && <button onClick={() => act('memory.review', { id: m.id, status: 'stale' })}>Mark out of date</button>}
                <button onClick={() => setEditing(m)}>Edit</button>
                <button onClick={() => act('memory.forget', { id: m.id })}>Forget</button>
                {m.evidence[0] ? (
                  <button className="quiet" onClick={() => nav.open(m.evidence[0]!.conversation_id, m.evidence[0]!.event_id)}>
                    See where this was said
                  </button>
                ) : (
                  <small>{m.extractor === 'user' ? 'Added by you' : 'Its source was deleted'}</small>
                )}
              </div>
            </li>
          ))}
        </ul>
      )}
      {!!repeated.data?.length && (
        <section>
          <h2>Seen again and again</h2>
          <p className="hint">Counted in this project’s conversations. A script, a note in the repository or a smaller output could save this work.</p>
          <ul className="memories">
            {repeated.data.map((r) => (
              <li key={r.kind + r.text}>
                <p className="meta">
                  <strong>{REPEATED[r.kind] ?? r.kind}</strong> <span>{r.kind === 'large_output' ? plural(r.count, 'time') : `in ${plural(r.count, 'conversation')}`}</span>
                </p>
                <p>{r.text}</p>
                <button className="quiet" onClick={() => nav.open(r.conversations[0]!)}>
                  See the latest one
                </button>
              </li>
            ))}
          </ul>
        </section>
      )}
      {editing && (
        <Modal title="Edit item" close={() => setEditing(undefined)}>
          <form
            onSubmit={(e) => {
              e.preventDefault();
              act('memory.review', { id: editing.id, status: 'confirmed', statement: new FormData(e.currentTarget).get('statement') }).then(() => setEditing(undefined));
            }}
          >
            <label>
              What should be remembered
              <textarea name="statement" required maxLength={4000} rows={4} defaultValue={editing.statement} />
            </label>
            <button className="primary">Save and confirm</button>
          </form>
        </Modal>
      )}
    </>
  );
}
