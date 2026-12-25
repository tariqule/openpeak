import type { ReactNode } from 'react';
import Markdown from 'react-markdown';
import gfm from 'remark-gfm';

const heading = ({ children }: { children?: ReactNode }) => <p className="heading">{children}</p>;

/** Imported text is untrusted: HTML stays text, and links and pictures are shown but never opened or loaded. */
export function Formatted({ text }: { text: string }) {
  return (
    <Markdown
      remarkPlugins={[gfm]}
      components={{
        a: ({ children, href }) => (
          <span className="link" title={href}>
            {children}
          </span>
        ),
        img: ({ alt }) => <>[picture{alt && `: ${alt}`}]</>,
        input: ({ checked }) => (checked ? '☑' : '☐'),
        h1: heading,
        h2: heading,
        h3: heading,
        h4: heading,
        h5: heading,
        h6: heading,
      }}
    >
      {text}
    </Markdown>
  );
}
