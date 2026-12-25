import { Ellipsis } from 'lucide-react';
import { type ReactNode, useCallback, useEffect, useRef, useState } from 'react';
import { type ApiError, call } from './api';

const PROVIDERS: Record<string, string> = {
  claude_code: 'Claude Code',
  codex: 'Codex',
  copilot: 'Copilot CLI',
  copilot_vscode: 'Copilot in VS Code',
  cursor: 'Cursor',
  gemini_cli: 'Gemini CLI',
  opencode: 'OpenCode',
  chatgpt: 'ChatGPT',
  claude_ai: 'Claude.ai',
};
export const providers = Object.keys(PROVIDERS);
export const providerName = (id: string) => PROVIDERS[id] ?? id;

export function when(iso: string | null): string {
  if (!iso) return 'Time unknown';
  const d = new Date(iso);
  const days = (Date.now() - d.getTime()) / 86400000;
  if (days < 1 && d.getDate() === new Date().getDate()) return d.toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' });
  return d.toLocaleDateString([], { month: 'short', day: 'numeric', year: days > 300 ? 'numeric' : undefined });
}

/** Heading for a date in a list that runs from new to old. */
export function period(iso: string | null): string {
  if (!iso) return 'Time unknown';
  const d = new Date(iso);
  const midnight = new Date().setHours(0, 0, 0, 0);
  const days = Math.ceil((midnight - d.getTime()) / 86400000);
  if (days <= 0) return 'Today';
  if (days === 1) return 'Yesterday';
  if (days < 7) return 'Earlier this week';
  return d.toLocaleDateString([], { month: 'long', year: 'numeric' });
}

export const bytes = (n: number | null) =>
  n === null ? 'Unknown' : n >= 1024 ** 3 ? `${(n / 1024 ** 3).toFixed(1)} GB` : n > 0 && n < 1024 ** 2 ? 'under 1 MB' : `${Math.round(n / 1024 ** 2)} MB`;

export const plural = (n: number, one: string, many = `${one}s`) => `${n.toLocaleString()} ${n === 1 ? one : many}`;

/** Loads data and reloads when the inputs change. Late answers to old questions are dropped. */
export function useCall<T>(method: string, params: Record<string, unknown> | null = null, on = true) {
  const [state, set] = useState<{ data?: T; error?: ApiError }>({});
  const [turn, setTurn] = useState(0);
  const key = JSON.stringify(params);
  useEffect(() => {
    if (!on) return;
    let live = true;
    call<T>(method, JSON.parse(key)).then(
      (data) => live && set({ data }),
      (error) => live && set((s) => ({ ...s, error })),
    );
    return () => {
      live = false;
    };
  }, [method, key, on, turn]);
  const reload = useCallback(() => setTurn((t) => t + 1), []);
  return { ...state, reload };
}

/** The shape of a conversation: message sizes from start to end. `wide` fills its container. */
export function Ridge({ points, provider, wide }: { points: number[]; provider: string; wide?: boolean }) {
  const p = points.length === 1 ? [points[0]!, points[0]!] : points;
  const step = 72 / Math.max(1, p.length - 1);
  const line = p.map((v, i) => `${(i * step).toFixed(1)},${(25 - v * 2.3).toFixed(1)}`).join(' ');
  return (
    <svg className={`ridge ${provider} ${wide ? 'wide' : ''}`} viewBox="0 0 72 28" preserveAspectRatio={wide ? 'none' : undefined} aria-hidden="true">
      <polygon points={`0,28 ${line} 72,28`} />
      <polyline points={line} />
    </svg>
  );
}

export function Provider({ id }: { id: string }) {
  return <span className={`provider ${id}`}>{providerName(id)}</span>;
}

/** Search marks matches with \u0001 and \u0002, so matched text is never treated as HTML. */
export function Marked({ text }: { text: string }) {
  return text.split('\u0001').map((part, i) => {
    if (i === 0) return part;
    const [hit, rest] = part.split('\u0002');
    return (
      <span key={i}>
        <mark>{hit}</mark>
        {rest}
      </span>
    );
  });
}

export function Notice({ title, children, action, tone = 'info' }: { title: string; children?: ReactNode; action?: ReactNode; tone?: 'info' | 'error' }) {
  return (
    <div className={`notice ${tone}`} role={tone === 'error' ? 'alert' : undefined}>
      <h2>{title}</h2>
      {children && <p>{children}</p>}
      {action}
    </div>
  );
}

export function Failure({ error, retry }: { error: ApiError; retry: () => void }) {
  return (
    <Notice tone="error" title="This could not be loaded" action={<button onClick={retry}>Try again</button>}>
      {error.message}
    </Notice>
  );
}

export const Loading = () => (
  <div className="loading" role="status">
    <span className="hidden">Loading…</span>
    <i />
    <i />
    <i />
  </div>
);

/** Less common actions. Closes after a choice, on Escape and when focus moves away. */
export function Menu({ label, children }: { label: string; children: ReactNode }) {
  const ref = useRef<HTMLDetailsElement>(null);
  const shut = () => ref.current?.removeAttribute('open');
  return (
    <details
      ref={ref}
      className="menu"
      onBlur={(e) => !e.currentTarget.contains(e.relatedTarget) && shut()}
      onKeyDown={(e) => {
        if (e.key !== 'Escape') return;
        shut();
        ref.current?.querySelector('summary')?.focus();
      }}
    >
      <summary>
        <Ellipsis aria-hidden="true" /> {label}
      </summary>
      {/* Safari does not focus a clicked button, so the panel takes focus and the menu stays open for the click. */}
      <div tabIndex={-1} onClick={shut}>
        {children}
      </div>
    </details>
  );
}

export function Modal({ title, close, children }: { title: string; close: () => void; children: ReactNode }) {
  const ref = useRef<HTMLDialogElement>(null);
  useEffect(() => ref.current?.showModal(), []);
  return (
    <dialog ref={ref} onClose={close} aria-label={title}>
      <header>
        <h2>{title}</h2>
        <button className="quiet" onClick={() => ref.current?.close()}>
          Close
        </button>
      </header>
      {children}
    </dialog>
  );
}

export function CopyButton({ text, label }: { text: string; label: string }) {
  const [state, set] = useState('');
  return (
    <button
      className="primary"
      onClick={() =>
        navigator.clipboard.writeText(text).then(
          () => set('Copied'),
          () => set('Copying failed'),
        )
      }
    >
      <span aria-live="polite">{state || label}</span>
    </button>
  );
}
