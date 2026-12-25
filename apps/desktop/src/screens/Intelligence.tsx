import { type ReactNode, useEffect, useState } from 'react';
import type { Nav } from '../App';
import { type ApiError, type Inference, type Intelligence, type LocalModel, type Preferences, type Snapshot, call } from '../api';
import { bytes, plural, useCall } from '../ui';

const JOBS = { chat: 'Understand conversations', embed: 'Search by meaning' } as const;
const BUILT_IN = 'built-in';

export function LocalIntelligence({ nav, children }: { nav: Nav; children: ReactNode }) {
  const { data: s, error, reload } = useCall<Intelligence>('intelligence.get');
  const load = useCall<Snapshot>('resource.snapshot');
  const [problem, setProblem] = useState<string>();
  useEffect(() => {
    const t = setInterval(() => {
      if (document.hidden) return;
      reload();
      load.reload();
    }, 2000);
    return () => clearInterval(t);
  }, [reload, load.reload]);
  if (!s) return error ? <p className="error">{error.message}</p> : null;
  const act = (method: string, params: Record<string, unknown> | null, said?: string) => {
    setProblem(undefined);
    return call(method, params)
      .then(
        () => said && nav.toast(said),
        (e: ApiError) => setProblem(e.message),
      )
      .then(reload);
  };
  const prefer = (change: Partial<Preferences>) => act('intelligence.set', { ...s.preferences, ...change });
  const own = s.config?.url === BUILT_IN ? s.config : null;
  const used = (m: LocalModel) => own?.[m.job === 'chat' ? 'chat_model' : 'embed_model'] === m.id;
  const use = (m: LocalModel) => {
    const config: Inference = { ...(own ?? { url: BUILT_IN, chat_model: null, embed_model: null }), [m.job === 'chat' ? 'chat_model' : 'embed_model']: m.id };
    return act('inference.set', { config }, `${m.name} is now used`);
  };
  const running = load.data?.agents.filter((a) => a.managed) ?? [];
  return (
    <section>
      <h2>Local intelligence</h2>
      <p>
        Optional. A small model on this computer can read your conversations and suggest project knowledge, titles and unfinished work. It needs no AI account and uses none of your
        allowances. Everything else in OpenPeak works without it.
      </p>
      {s.config && (
        <div role="status">
          {s.study.running ? (
            <p>
              {s.study.task || 'Starting'}: {s.study.done.toLocaleString()} of {s.study.total.toLocaleString()}. {plural(s.study.found, 'new note')} to review.
            </p>
          ) : (
            <p>
              {s.study.note ?? (s.config.chat_model ? (s.waiting ? `${plural(s.waiting, 'conversation')} not read yet.` : 'All conversations have been read.') : 'Search by meaning is on.')}
            </p>
          )}
          {running.length > 0 && (
            <p className="hint">
              In memory now: {s.loaded.map((id) => s.models.find((m) => m.id === id)?.name).join(' and ')}, using {bytes(running.reduce((n, a) => n + a.memory, 0))} of memory and{' '}
              {Math.round(running.reduce((n, a) => n + a.cpu_percent, 0))}% of one processor core. It is unloaded after a minute without work. macOS does not report graphics use for single
              programs.
            </p>
          )}
        </div>
      )}
      {s.config && (
        <div className="actions">
          {s.study.running ? (
            <button onClick={() => act('intelligence.stop', null)}>Stop</button>
          ) : (
            <button disabled={!s.waiting && !s.config.embed_model} onClick={() => act('intelligence.start', {})}>
              Read them now
            </button>
          )}
          <button onClick={() => act('intelligence.clear', null, 'Suggestions removed. What you confirmed or named yourself is still there')}>Remove all suggestions</button>
          <button onClick={() => act('inference.set', { config: null }, 'Local intelligence turned off')}>Turn off</button>
        </div>
      )}
      {problem && (
        <p className="error" role="alert">
          {problem}
        </p>
      )}
      {!s.supported && <p>OpenPeak can run models itself only on Macs with Apple silicon. You can connect a model server below.</p>}
      {s.supported &&
        (Object.keys(JOBS) as (keyof typeof JOBS)[]).map((job) => (
          <div key={job}>
            <h3>{JOBS[job]}</h3>
            <ul className="sources">
              {s.models
                .filter((m) => m.job === job)
                .map((m) => (
                  <li key={m.id}>
                    <div>
                      <p>
                        <strong>{m.name}</strong> {m.recommended && <span className="hint">Recommended for this Mac</span>}
                      </p>
                      <p>{m.about}</p>
                      <p className="hint">
                        {m.to_download > 0 ? `${bytes(m.to_download)} to download` : `${bytes(m.bytes)} on disk`}, about {bytes(m.memory)} of memory while working, {m.license} license
                      </p>
                      {s.download?.id === m.id && (
                        <progress aria-label={`Downloading ${m.name}`} value={s.download.bytes} max={m.to_download || m.bytes}>
                          {bytes(s.download.bytes)}
                        </progress>
                      )}
                    </div>
                    {s.download?.id === m.id ? (
                      <button onClick={() => act('model.cancel', null)}>Pause download</button>
                    ) : !m.installed || m.to_download > 0 ? (
                      <button
                        className={m.recommended ? 'primary' : ''}
                        disabled={!!s.download || s.preferences.local_only}
                        aria-label={`Download ${m.name}`}
                        onClick={() => act('model.install', { id: m.id }, `${m.name} is ready`)}
                      >
                        Download
                      </button>
                    ) : (
                      <>
                        {used(m) ? (
                          <span>In use</span>
                        ) : (
                          <button aria-label={`Use ${m.name}`} onClick={() => use(m)}>
                            Use
                          </button>
                        )}
                        <button aria-label={`Remove ${m.name}`} onClick={() => act('model.remove', { id: m.id }, `${m.name} removed from this Mac`)}>
                          Remove
                        </button>
                      </>
                    )}
                  </li>
                ))}
            </ul>
          </div>
        ))}
      {s.supported && (
        <p className="hint">Downloads come from huggingface.co and github.com, only when you press Download, and are checked before use. The model itself cannot open connections.</p>
      )}
      <h3>How it works in the background</h3>
      <label className="check">
        <input type="checkbox" checked={s.preferences.background} onChange={(e) => prefer({ background: e.target.checked })} />
        Read new conversations after each import, with pauses to keep this Mac cool
      </label>
      <label className="check">
        <input type="checkbox" checked={s.preferences.on_battery} onChange={(e) => prefer({ on_battery: e.target.checked })} />
        Also when running on battery
      </label>
      <label className="check">
        <input type="checkbox" checked={s.preferences.local_only} onChange={(e) => prefer({ local_only: e.target.checked })} />
        Local-only mode: OpenPeak never connects to another computer, not even to download a model
      </label>
      <label className="inline">
        Most memory one model may use
        <select value={s.preferences.memory_limit ?? ''} onChange={(e) => prefer({ memory_limit: Number(e.target.value) || null })}>
          <option value="">No limit</option>
          {[1, 2, 4].map((gb) => (
            <option key={gb} value={gb * 1024 ** 3}>
              {gb} GB
            </option>
          ))}
        </select>
      </label>
      <details>
        <summary>Use a model server you already run</summary>
        {children}
      </details>
    </section>
  );
}
