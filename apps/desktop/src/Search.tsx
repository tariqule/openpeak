import { useEffect, useRef, useState } from 'react';
import type { Page } from './api';
import { Marked, Provider, Ridge, useCall, when } from './ui';

/** The search window: type, arrow to a result, press Return. */
export function Search({ open, close }: { open: (id: number, event?: number | null) => void; close: () => void }) {
  const ref = useRef<HTMLDialogElement>(null);
  const [text, setText] = useState('');
  const [query, setQuery] = useState('');
  const [at, setAt] = useState(0);
  const { data, error } = useCall<Page>('search', { query, limit: 8 });
  const hits = data?.hits ?? [];
  useEffect(() => ref.current?.showModal(), []);
  useEffect(() => {
    const t = setTimeout(() => {
      setQuery(text);
      setAt(0);
    }, 120);
    return () => clearTimeout(t);
  }, [text]);
  return (
    <dialog ref={ref} className="search" onClose={close} aria-label="Search conversations" onClick={(e) => e.target === ref.current && ref.current.close()}>
      <input
        type="search"
        placeholder="What are you looking for?"
        aria-label="Search conversations"
        role="combobox"
        aria-expanded="true"
        aria-controls="results"
        autoFocus
        aria-activedescendant={hits[at] ? `r${hits[at].id}` : undefined}
        value={text}
        onChange={(e) => setText(e.target.value)}
        onKeyDown={(e) => {
          const step = e.key === 'ArrowDown' ? 1 : e.key === 'ArrowUp' ? -1 : 0;
          if (step && hits.length) {
            e.preventDefault();
            setAt((at + step + hits.length) % hits.length);
          }
          // A search field would use the first Escape to clear itself.
          if (e.key === 'Escape') {
            e.preventDefault();
            ref.current?.close();
          }
          if (e.key === 'Enter' && hits[at]) open(hits[at].id, hits[at].event_id);
        }}
      />
      <p className="hint" role="status">
        {error
          ? error.message
          : !query
            ? 'Recent conversations'
            : !data
              ? 'Searching…'
              : hits.length === 0
                ? 'No matches. Try fewer or different words.'
                : data.exact
                  ? `${hits.length}${data.next ? '+' : ''} matching`
                  : 'No message has all of these words. Closest matches:'}
      </p>
      <ul id="results" role="listbox" aria-label="Results">
        {hits.map((h, i) => (
          <li key={h.id} id={`r${h.id}`} role="option" aria-selected={i === at} onMouseMove={() => setAt(i)} onClick={() => open(h.id, h.event_id)}>
            <Ridge points={h.ridge} provider={h.provider} />
            <div>
              <strong>{h.title}</strong>
              {h.snippet && (
                <span className="snippet">
                  <Marked text={h.snippet} />
                </span>
              )}
              <span className="meta">
                <Provider id={h.provider} /> {h.project && <span>{h.project}</span>} <span>{when(h.last_at)}</span>
              </span>
            </div>
          </li>
        ))}
      </ul>
      <footer>
        <span>
          <kbd>↑</kbd> <kbd>↓</kbd> to choose
        </span>
        <span>
          <kbd>↵</kbd> to open
        </span>
        <span>
          <kbd>esc</kbd> to close
        </span>
      </footer>
    </dialog>
  );
}
