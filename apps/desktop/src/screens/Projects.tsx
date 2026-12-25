import { useState } from 'react';
import type { Nav } from '../App';
import { type ApiError, type Project, call } from '../api';
import { Failure, Loading, Modal, Notice, plural, providerName, useCall, when } from '../ui';

export function Projects({ nav }: { nav: Nav }) {
  const { data, error, reload } = useCall<Project[]>('project.list');
  const [edit, setEdit] = useState<Project | 'new'>();
  const [problem, setProblem] = useState<string>();
  if (error) return <Failure error={error} retry={reload} />;
  if (!data) return <Loading />;
  const act = (method: string, params: Record<string, unknown>, said: string, undo: boolean) =>
    call(method, params).then(
      () => {
        nav.toast(said, undo);
        setEdit(undefined);
        reload();
      },
      (e: ApiError) => setProblem(e.message),
    );
  return (
    <>
      <header className="head">
        <h1>Projects</h1>
        <button onClick={() => setEdit('new')}>New collection</button>
      </header>
      {data.length === 0 && <Notice title="No projects yet">Projects appear when you import conversations. Each repository becomes one.</Notice>}
      <ul className="sources">
        {data.map((p) => (
          <li key={p.id}>
            <div>
              <button className="quiet name" onClick={() => nav.go('Conversations', p.id)}>
                {p.name}
              </button>
              <p className="hint">
                {plural(p.conversations, 'conversation')}
                {p.providers.length > 0 && ` with ${p.providers.map(providerName).join(', ')}`}
                {p.last_at && `, last active ${when(p.last_at)}`}
              </p>
              {p.path && (
                <p className="path">
                  {p.path}
                  {!p.is_repo && ' (not a Git repository)'}
                </p>
              )}
            </div>
            <button aria-label={`Edit ${p.name}`} onClick={() => setEdit(p)}>
              Edit
            </button>
          </li>
        ))}
      </ul>
      {edit && (
        <Modal title={edit === 'new' ? 'New collection' : `Edit ${edit.name}`} close={() => setEdit(undefined)}>
          <form
            onSubmit={(e) => {
              e.preventDefault();
              const name = String(new FormData(e.currentTarget).get('name'));
              if (edit === 'new') act('project.create', { name }, 'Collection created', false);
              else act('project.rename', { id: edit.id, name }, 'Project renamed', true);
            }}
          >
            <label>
              Name
              <input name="name" required maxLength={200} defaultValue={edit === 'new' ? '' : edit.name} />
            </label>
            <button className="primary">{edit === 'new' ? 'Create collection' : 'Rename'}</button>
          </form>
          {edit !== 'new' && data.length > 1 && (
            <form
              onSubmit={(e) => {
                e.preventDefault();
                act('project.merge', { from: edit.id, into: Number(new FormData(e.currentTarget).get('into')) }, 'Projects merged', true);
              }}
            >
              <label>
                Merge into
                <select name="into">
                  {data
                    .filter((p) => p.id !== edit.id)
                    .map((p) => (
                      <option key={p.id} value={p.id}>
                        {p.name} {p.path && `(${p.path})`}
                      </option>
                    ))}
                </select>
              </label>
              <button>Merge</button>
            </form>
          )}
          {problem && (
            <p className="error" role="alert">
              {problem}
            </p>
          )}
        </Modal>
      )}
    </>
  );
}
