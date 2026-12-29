import { useEffect, useMemo, useState } from "react";
import { Marked } from "marked";
import { parseDelimited } from "../../lib/delimited";
import { HtmlContent } from "./HtmlContent";
import { PlainTextPreview } from "./ReadableCard";

/** Coloring blocks the page; beyond this, plain text at once beats colors later. */
const MAX_HIGHLIGHT_LENGTH = 100_000;
const MAX_ROWS = 500;

export function CodePreview({ text, name }: { text: string; name: string }) {
  const [html, setHtml] = useState<string | null>(null);

  useEffect(() => {
    if (text.length > MAX_HIGHLIGHT_LENGTH) return;
    let cancelled = false;
    // Loaded with the first text file: most previews never need it.
    import("../../lib/highlight")
      .then(({ highlight }) => {
        if (!cancelled) setHtml(highlight(text, name));
      })
      .catch((e) => console.error("Failed to load syntax highlighting:", e));
    return () => {
      cancelled = true;
    };
  }, [text, name]);

  if (html === null) return <PlainTextPreview text={text} />;
  return (
    <pre
      className="font-mono text-sm leading-relaxed break-words whitespace-pre-wrap text-foreground"
      dangerouslySetInnerHTML={{ __html: html }}
    />
  );
}

const markdown = new Marked({
  gfm: true,
  renderer: {
    // Relative images cannot be found from here, and remote ones would tell their server
    // that the file was looked at.
    image: ({ text }) => (text ? `<em>${escapeHtml(text)}</em>` : ""),
  },
});

function escapeHtml(text: string) {
  return text.replace(/[&<>"]/g, (c) => `&#${c.charCodeAt(0)};`);
}

export function MarkdownPreview({ text }: { text: string }) {
  const html = useMemo(() => markdown.parse(text, { async: false }), [text]);
  return <HtmlContent html={html} className="markdown" />;
}

export function TablePreview({ text }: { text: string }) {
  const [header = [], ...rows] = useMemo(() => parseDelimited(text, MAX_ROWS + 1), [text]);
  const cell = "max-w-80 truncate border-b border-surface-border px-2.5 py-1.5 text-left";

  return (
    <table className="min-w-full border-collapse text-sm text-foreground">
      <thead>
        <tr>
          {header.map((value, column) => (
            <th key={column} title={value} className={`${cell} font-medium`}>
              {value}
            </th>
          ))}
        </tr>
      </thead>
      <tbody>
        {rows.map((row, index) => (
          <tr key={index}>
            {header.map((_, column) => (
              <td key={column} title={row[column]} className={cell}>
                {row[column]}
              </td>
            ))}
          </tr>
        ))}
      </tbody>
    </table>
  );
}
